import hashlib
import io
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
import zipfile

from host import paragraph, serve


class PreviewTest(unittest.TestCase):
    def test_strict(self):
        buffer = io.BytesIO()
        with zipfile.ZipFile(buffer, "w") as doc:
            doc.writestr("word/document.xml", (
                '<w:document xmlns:w="http://purl.oclc.org/ooxml/wordprocessingml/main">'
                '<w:p><w:pPr><w:tabs><w:tab w:val="left" w:pos="720"/></w:tabs></w:pPr>'
                '<w:r><w:t>Total</w:t><w:tab/><w:t>500</w:t>'
                '<w:br/><w:t>Paid</w:t><w:cr/></w:r>'
                '<w:del><w:r><w:br/><w:tab/></w:r></w:del>'
                '<w:moveFrom><w:r><w:t>Old</w:t></w:r></w:moveFrom></w:p></w:document>'
            ))
        self.assertEqual(paragraph(buffer.getvalue(), 1), b"Total\t500\nPaid\n")

    def test_preview_copy_and_revoke(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            word = root / "sample.docx"
            with zipfile.ZipFile(word, "w") as doc:
                doc.writestr("word/document.xml", (
                    '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">'
                    '<w:p><w:t>First</w:t></w:p><w:p><w:t>Second</w:t></w:p></w:document>'
                ))
                doc.writestr("media", b"a" * 65000)
            grants = root / "grants.json"
            item = "a" * 32
            for path, page in [(Path("tests/fixtures/sample.pdf").resolve(), 1), (word, 2)]:
                data = path.read_bytes()
                entry = {"path": str(path), "sha256": hashlib.sha256(data).hexdigest()}
                grants.write_text(json.dumps({item: entry}))
                output = io.BytesIO()
                serve(grants, f"preview {item} {page}", output)
                payload = output.getvalue().split(b"\n", 1)[1]
                self.assertTrue(payload)
                if path == word:
                    self.assertEqual(payload, b"Second")
                with self.assertRaises(ValueError):
                    serve(grants, f"copy {item} 1", io.BytesIO())
                entry["export"] = True
                grants.write_text(json.dumps({item: entry}))
                output = io.BytesIO()
                serve(grants, f"copy {item} 1", output)
                self.assertEqual(output.getvalue().split(b"\n", 1)[1], data)

            class Interrupt(io.BytesIO):
                def flush(self):
                    grants.write_text("{}")

            partial = Interrupt()
            with self.assertRaises(KeyError):
                serve(grants, f"copy {item} 1", partial)
            self.assertLess(len(partial.getvalue()), len(data))
            with self.assertRaises(KeyError):
                serve(grants, f"preview {item} 1", io.BytesIO())


if __name__ == "__main__":
    unittest.main()
