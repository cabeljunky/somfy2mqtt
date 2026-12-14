import os
import unittest
from unittest.mock import patch

from pigpio_client import connect_pigpio, pigpio_target, uses_remote_pigpio


class FakePigpio:
    def __init__(self):
        self.args = []

    def pi(self, *args):
        self.args.append(args)
        return "connection"


class PigpioClientTest(unittest.TestCase):
    def test_defaults_to_local_pigpio(self):
        with patch.dict(os.environ, {}, clear=True):
            pigpio = FakePigpio()

            self.assertEqual((None, None), pigpio_target())
            self.assertEqual("connection", connect_pigpio(pigpio))
            self.assertEqual([()], pigpio.args)
            self.assertFalse(uses_remote_pigpio())

    def test_explicit_localhost_does_not_select_remote_daemon(self):
        for host in ("localhost", "127.0.0.2", "::1"):
            with self.subTest(host=host), patch.dict(os.environ, {"PIGPIO_ADDR": host}):
                self.assertFalse(uses_remote_pigpio())

    def test_connects_to_remote_host_and_configured_port(self):
        with patch.dict(os.environ, {"PIGPIO_ADDR": "rpi.local", "PIGPIO_PORT": "8889"}):
            pigpio = FakePigpio()

            self.assertEqual("connection", connect_pigpio(pigpio))
            self.assertEqual([("rpi.local", 8889)], pigpio.args)
            self.assertTrue(uses_remote_pigpio())

    def test_rejects_invalid_port(self):
        with patch.dict(os.environ, {"PIGPIO_PORT": "70000"}):
            with self.assertRaisesRegex(ValueError, "PIGPIO_PORT"):
                pigpio_target()


if __name__ == "__main__":
    unittest.main()
