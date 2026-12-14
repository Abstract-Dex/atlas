"""Writes tests/fixtures/sample.pdf: two pages of text and one figure.

The last paragraph of page 1 runs on at the top of page 2, so a passage can
cross the page break. Standard library only; run it from the repository root.
"""
import zlib

W, H = 612, 792
LOREM = ("Atlas keeps every passage anchored to the page it came from, so an answer can cite the exact region "
         "of the document that supports it. ")


def text_lines(lines, x, y, size=11, leading=15):
    out = [f"BT /F1 {size} Tf {leading} TL {x} {y} Td"]
    for line in lines:
        safe = line.replace("\\", "\\\\").replace("(", "\\(").replace(")", "\\)")
        out.append(f"({safe}) Tj T*")
    out.append("ET")
    return "\n".join(out)


def wrap(text, width=88):
    words, lines, line = text.split(), [], ""
    for word in words:
        if len(line) + len(word) + 1 > width:
            lines.append(line)
            line = word
        else:
            line = f"{line} {word}".strip()
    return lines + [line]


# The paragraph that crosses the page break: nine lines on page 1, the rest on page 2.
BREAKING = wrap("The second survey found that the eastern plots held more moisture than expected. " + LOREM * 9)
assert len(BREAKING) > 12

page1 = "\n".join([
    text_lines(["Quarterly Field Report"], 72, 720, size=20),
    text_lines(wrap("This report describes the survey of the northern sites. " + LOREM * 3), 72, 680),
    # The chart: a 300 x 180 point image with a caption under it.
    "q 300 0 0 180 72 400 cm /Im1 Do Q",
    text_lines(["Figure 1: Soil samples collected per site."], 72, 385, size=10),
    text_lines(BREAKING[:9], 72, 340),
])
page2 = "\n".join([
    text_lines(BREAKING[9:], 72, 720),
    text_lines(["Conclusions"], 72, 560, size=16),
    text_lines(wrap("The sites should be visited again in spring, when the ground has thawed. " + LOREM * 2), 72, 530),
])

# The image: vertical bars of different heights on white, as raw RGB.
iw, ih = 150, 90
bars = [(20, 70, (200, 60, 60)), (50, 40, (60, 120, 200)), (80, 80, (60, 160, 90)), (110, 55, (220, 160, 40))]
rows = bytearray()
for y in range(ih):
    for x in range(iw):
        colour = (255, 255, 255)
        for bx, bh, c in bars:
            if bx <= x < bx + 22 and y >= ih - bh:
                colour = c
        rows.extend(colour)
image = zlib.compress(bytes(rows))

objects = []


def add(body):
    objects.append(body if isinstance(body, bytes) else body.encode("latin-1"))
    return len(objects)


def stream(content, extra=""):
    data = content if isinstance(content, bytes) else content.encode("latin-1")
    return f"<< /Length {len(data)}{extra} >>\nstream\n".encode() + data + b"\nendstream"


font = add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")
img = add(stream(image, f" /Type /XObject /Subtype /Image /Width {iw} /Height {ih} /ColorSpace /DeviceRGB "
                        "/BitsPerComponent 8 /Filter /FlateDecode"))
resources = f"<< /Font << /F1 {font} 0 R >> /XObject << /Im1 {img} 0 R >> >>"
c1, c2 = add(stream(page1)), add(stream(page2))
pages_id = len(objects) + 4  # after the two pages and the catalog
p1 = add(f"<< /Type /Page /Parent {pages_id} 0 R /MediaBox [0 0 {W} {H}] /Resources {resources} /Contents {c1} 0 R >>")
p2 = add(f"<< /Type /Page /Parent {pages_id} 0 R /MediaBox [0 0 {W} {H}] /Resources {resources} /Contents {c2} 0 R >>")
catalog = add(f"<< /Type /Catalog /Pages {pages_id} 0 R >>")
assert add(f"<< /Type /Pages /Kids [{p1} 0 R {p2} 0 R] /Count 2 >>") == pages_id

out = bytearray(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n")
offsets = []
for number, body in enumerate(objects, 1):
    offsets.append(len(out))
    out += f"{number} 0 obj\n".encode() + body + b"\nendobj\n"
xref = len(out)
out += f"xref\n0 {len(objects) + 1}\n0000000000 65535 f \n".encode()
out += "".join(f"{o:010d} 00000 n \n" for o in offsets).encode()
out += f"trailer\n<< /Size {len(objects) + 1} /Root {catalog} 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode()
open("tests/fixtures/sample.pdf", "wb").write(out)
