import hashlib
import io
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
from zipfile import ZipFile

import worker


class SigningTest(unittest.TestCase):
    def setUp(self):
        self.temp = TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.state = Path(self.temp.name)
        self.product = {"repository": "org/product", "files": ["a/Product-{version}.exe", "b/Product.msi"],
                        "certificate_sha256": "pin", "finalizer": "finish.yml"}
        self.buffer = io.BytesIO()
        with ZipFile(self.buffer, "w") as z:
            z.writestr("a/Product-1.2.3.exe", b"exe")
            z.writestr("b/Product.msi", b"msi")
        self.artifact = {"id": 123, "digest": "sha256:" + hashlib.sha256(self.buffer.getvalue()).hexdigest()}

    def test_reject_unexpected_archive_member(self):
        self.buffer.seek(0)
        with self.assertRaises(ValueError):
            worker.extract(self.buffer, ["a/Product-1.2.3.exe"], self.state)
        self.assertFalse(list(self.state.iterdir()))

    def test_reject_untrusted_commit(self):
        run = {"id": 1, "event": "push", "head_branch": "v1.2.3", "head_repository": {"full_name": "org/product"},
               "path": ".github/workflows/build.yml", "status": "completed", "conclusion": "success", "head_sha": "abc"}
        self.product.update(workflow="build.yml", artifact="to-sign", branch="main")
        pages = worker.json.dumps([{"workflow_runs": [run]}])
        responses = [{"artifacts": [{"name": "to-sign", "expired": False}]},
                     {"object": {"type": "commit", "sha": "abc"}}, {"status": "diverged"}]
        with patch.object(worker, "gh", return_value=pages), patch.object(worker, "api", side_effect=responses):
            with self.assertRaisesRegex(ValueError, "outside"):
                worker.source(self.product, "v1.2.3")

    def test_resume_partial_upload_and_dispatch_once(self):
        assets, uploads, dispatches = {}, [], []
        def gh(*args, output=None):
            if args[0] == "api":
                output.write(self.buffer.getvalue())
            elif args[0] == "release":
                path = args[3]
                name = Path(path).name
                uploads.append(name)
                if len(uploads) == 2:
                    raise ConnectionError()
                assets[name] = dict(name=name, digest=worker.digest(Path(path)), state="uploaded")
            else:
                dispatches.append(args)
        with patch.object(worker, "source", return_value=(9, self.artifact, True)), patch.object(worker, "HOME", self.state), \
             patch.object(worker, "draft", side_effect=lambda *a: {"databaseId": 7, "assets": list(assets.values())}), \
             patch.object(worker, "gh", side_effect=gh), patch.object(worker, "notify"), patch.object(worker, "sign"):
            with self.assertRaises(ConnectionError):
                worker.process(self.product, "v1.2.3", self.state)
            worker.process(self.product, "v1.2.3", self.state)
            worker.process(self.product, "v1.2.3", self.state)
        self.assertEqual(uploads, ["Product-1.2.3.exe", "Product.msi", "Product.msi"])
        self.assertEqual(len(dispatches), 1)


if __name__ == "__main__":
    unittest.main()
