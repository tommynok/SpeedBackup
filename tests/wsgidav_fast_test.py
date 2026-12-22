import socket
import sys
import unittest
from types import SimpleNamespace
from unittest.mock import Mock

from ci.wsgidav_fast import SEND_BUFFER, tune_listener, tuned_cheroot


class SendBufferTests(unittest.TestCase):
    def test_tune_only_small_send_buffer(self):
        sock = Mock()
        sock.getsockopt.side_effect = [65536, SEND_BUFFER]
        tune_listener(sock)
        sock.setsockopt.assert_called_once_with(socket.SOL_SOCKET, socket.SO_SNDBUF, SEND_BUFFER)

    def test_preserve_larger_buffer(self):
        sock = Mock()
        sock.getsockopt.return_value = 2 * SEND_BUFFER
        tune_listener(sock)
        sock.setsockopt.assert_not_called()

    def test_unsupported_option_is_nonfatal(self):
        sock = Mock()
        sock.getsockopt.return_value = 65536
        sock.setsockopt.side_effect = OSError(22, "unsupported")
        with self.assertLogs(level="WARNING"):
            tune_listener(sock)

    def test_inherited_hook_is_restored_on_error(self):
        class Base:
            def prepare(self):
                self.socket = Mock(family=socket.AF_INET6)
                self.socket.getsockopt.return_value = SEND_BUFFER
                return 7

        class Server(Base):
            pass

        with self.assertRaises(KeyboardInterrupt):
            with tuned_cheroot(SimpleNamespace(Server=Server)):
                instance = Server()
                self.assertEqual(instance.prepare(), 7)
                instance.socket.getsockopt.assert_called_once()
                raise KeyboardInterrupt
        self.assertNotIn("prepare", vars(Server))

    @unittest.skipUnless(sys.platform == "win32", "Windows TCP listener")
    def test_accepted_socket_inherits_buffer(self):
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            listener.listen()
            tune_listener(listener)
            with socket.create_connection(listener.getsockname(), timeout=3):
                with listener.accept()[0] as peer:
                    actual = peer.getsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF)
                    self.assertGreaterEqual(actual, SEND_BUFFER)

    def test_verify_failure_is_distinct(self):
        sock = Mock()
        sock.getsockopt.side_effect = [65536, OSError(22, "unsupported")]
        with self.assertLogs(level="WARNING") as messages:
            tune_listener(sock)
        self.assertIn("Cannot verify", messages.output[0])
