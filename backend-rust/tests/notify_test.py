"""Offline checks for the host-only notification sender. Never use real destinations."""
from pathlib import Path
import importlib.util
import json
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("sender", Path(__file__).resolve().parents[1] / "src/notify.py")
sender = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sender)


class Notifications(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.path = Path(folder.name) / "config"
        self.path.write_text(json.dumps({
            "smtp": {"host": "mail.invalid", "user": "test", "password": "unused",
                     "from": "test@example.invalid", "to": "ops@example.invalid"},
            "telegram": {"token": "test", "chat_id": "45"}
        }))

    def test_insecure_webhook_rejected(self):
        with self.assertRaises(ValueError):
            sender.post("http://example.invalid", {})

    def test_telegram(self):
        with patch.object(sender, "post") as post:
            sender.send(self.path, "telegram", "backup_failed", {"engine":"site", "job":9, "schedule":2})
            url, body = post.call_args.args
            self.assertEqual(url, "https://api.telegram.org/bottest/sendMessage")
            self.assertEqual(body["chat_id"], "45")
            self.assertIn("#9", body["text"])

    def test_smtp(self):
        with patch.object(sender.smtplib, "SMTP_SSL") as connect:
            sender.send(self.path, "smtp", "alert", {"metric":"cpu", "threshold":90, "percent":98.5})
            client = connect.return_value
            client.login.assert_called_once_with("test", "unused")
            mail = client.send_message.call_args.args[0]
            self.assertIn("98.5%", str(mail["Subject"]))
            self.assertEqual(mail["To"], "ops@example.invalid")


if __name__ == "__main__":
    unittest.main()
