"""Optional Windows launcher for an existing WsgiDAV / Cheroot configuration."""

import logging
import socket
import sys
from contextlib import contextmanager

SEND_BUFFER = 4 * 1024 * 1024


def tune_listener(listener):
    # Windows CPython accept() inheritance is covered by the loopback test.
    # Do not shrink an operator-provisioned buffer or change the receive window.
    try:
        current = listener.getsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF)
        if current >= SEND_BUFFER:
            return
        listener.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, SEND_BUFFER)
    except OSError as exc:
        logging.warning("WebDAV send buffer tuning unavailable (%s)", exc.errno)
        return
    try:
        actual = listener.getsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF)
        if actual < SEND_BUFFER:
            logging.warning("WebDAV send buffer capped at %d bytes", actual)
    except OSError as exc:
        logging.warning("Cannot verify WebDAV send buffer (%s)", exc.errno)


@contextmanager
def tuned_cheroot(wsgi):
    # Scope the override to this standalone CLI process. Leave WsgiDAV in
    # charge of configuration, authentication, TLS and server shutdown.
    server = wsgi.Server
    inherited = "prepare" not in vars(server)
    original = server.prepare

    def prepare(self, *args, **kwargs):
        result = original(self, *args, **kwargs)
        listener = self.socket
        if listener.family in (socket.AF_INET, socket.AF_INET6):
            tune_listener(listener)
        return result

    server.prepare = prepare
    try:
        yield
    finally:
        if inherited:
            del server.prepare
        else:
            server.prepare = original


def main():
    if sys.platform != "win32":
        raise SystemExit("This launcher targets Windows TCP listeners only.")
    from cheroot import wsgi
    from wsgidav.server import server_cli

    with tuned_cheroot(wsgi):
        server_cli.run()


if __name__ == "__main__":
    main()
