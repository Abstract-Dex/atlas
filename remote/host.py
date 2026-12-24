"""One forced-command SSH request. The grants file belongs to this pairing."""
import hashlib
import io
import json
import os
from pathlib import Path
import re
import resource
import stat
import subprocess
import sys
import xml.etree.ElementTree as ET
import zipfile

LIMIT = 15 * 1024 * 1024


def require(ok):
    if not ok:
        raise ValueError("Preview unavailable")


def paragraph(data, number):
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        info = archive.getinfo("word/document.xml")
        require(info.file_size <= 4 * 1024 * 1024)
        xml = archive.read(info)
    require(b"<!DOCTYPE" not in xml and b"\0" not in xml)
    doc = ET.fromstring(xml)
    require(doc.tag.endswith("}document"))
    word = doc.tag[:-len("document")]
    require(word in (
        "{http://schemas.openxmlformats.org/wordprocessingml/2006/main}",
        "{http://purl.oclc.org/ooxml/wordprocessingml/main}",
    ))
    def visible(node):
        if node.tag in (word + "pPr", word + "rPr", word + "del", word + "moveFrom"):
            return
        yield node
        for child in node:
            yield from visible(child)

    paragraphs = (node for node in visible(doc) if node.tag == word + "p")
    for index, node in enumerate(paragraphs, 1):
        if index == number:
            breaks = {word + "tab": "\t", word + "br": "\n", word + "cr": "\n"}
            return "".join(
                (part.text or "") if part.tag == word + "t" else breaks.get(part.tag, "")
                for part in visible(node)
            ).encode()
    raise ValueError("Unknown paragraph")


def read_original(path):
    require(path.is_absolute() and ".." not in path.parts)
    directory = os.open("/", os.O_DIRECTORY)
    try:
        for part in path.parts[1:-1]:
            child = os.open(part, os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=directory)
            os.close(directory)
            directory = child
        fd = os.open(path.name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=directory)
        with os.fdopen(fd, "rb") as source:
            require(stat.S_ISREG(os.fstat(fd).st_mode))
            return source.read(LIMIT + 1)
    finally:
        os.close(directory)


def serve(manifest, request, output):
    operation, item, position = request.split()
    require(operation in ("preview", "copy") and re.fullmatch("[a-f0-9]{32}", item))
    number = int(position)
    require(0 < number <= 100000)

    def grant():
        entry = json.loads(manifest.read_text())[item]
        require(operation == "preview" or entry.get("export") is True)
        return entry

    entry = grant()
    path = Path(entry["path"])
    data = read_original(path)
    digest = hashlib.sha256(data).hexdigest()
    require(len(data) <= LIMIT and digest == entry["sha256"])
    kind = path.suffix.lower().lstrip(".")
    require(kind in ("pdf", "docx"))
    if operation == "copy":
        payload = data
    elif kind == "pdf":
        page = str(number)
        payload = subprocess.run(
            ["pdftotext", "-f", page, "-l", page, "-", "-"], input=data,
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=10, check=True
        ).stdout
    else:
        payload = paragraph(data, number)
    require(0 < len(payload) <= (LIMIT if operation == "copy" else 256 * 1024))
    header = f"{kind} {digest} {len(payload)}\n".encode()
    for start in range(0, len(payload), 32768):
        require(grant() == entry)
        if start == 0:
            output.write(header)
        output.write(payload[start:start + 32768])
        output.flush()
    require(grant() == entry)


if __name__ == "__main__":
    try:
        resource.setrlimit(resource.RLIMIT_AS, (512 << 20, 512 << 20))
        serve(Path(sys.argv[1]), os.environ["SSH_ORIGINAL_COMMAND"], sys.stdout.buffer)
    except Exception:
        sys.exit(1)
