"""Apply after the Android Samba recipe, before building client/smbclient."""
from pathlib import Path
import hashlib
import sys


def apply(root):
    changes = {
        "lib/cmdline/cmdline.c": (
            "c944d305b2862596f3673ba04006d3e76f144fa0a7309f2154513a87e61cbf4b",
            [("\t\t\tskip_password_callback = true;\n\t\t}\n\t\tbreak;\n\tcase 'N':",
              """\t\t\t/* -A always means an explicit identity, including DFS reconnects. */
\t\t\tif (cli_credentials_is_anonymous(creds) ||
\t\t\t    setenv("SB_SMB_REQUIRE_IDENTITY", "1", 1) != 0) {
\t\t\t\tfprintf(stderr, "session setup failed: NT_STATUS_LOGON_FAILURE\\n");
\t\t\t\texit(1);
\t\t\t}
""")]),
        "source3/libsmb/cliconnect.c": (
            "f19430986eb3f70f614533902ad02bfcac1a0f2615cf51ccc2ad9ee77ea6aabf",
            [('#include "auth/credentials/credentials.h"',
              '#include "libcli/smb/smb2_constants.h"\n'),
             ("\tstatus = auth_generic_client_start(state->auth_generic,",
              """\tif (getenv("SB_SMB_REQUIRE_IDENTITY") != NULL &&
\t    (state->is_anonymous ||
\t     smbXcli_conn_protocol(cli->conn) < PROTOCOL_SMB2_02)) {
\t\ttevent_req_nterror(req, NT_STATUS_LOGON_FAILURE);
\t\treturn tevent_req_post(req, ev);
\t}

"""),
             ("\t\tis_guest = smbXcli_session_is_guest(session);",
              """\t\t/* Inspect SESSION_SETUP before Samba normalizes a guest login.
\t\t * The convenience is_guest helper can mask flags under signing. */
\t\tif (getenv("SB_SMB_REQUIRE_IDENTITY") != NULL &&
\t\t    (session == NULL ||
\t\t     smbXcli_conn_protocol(state->cli->conn) < PROTOCOL_SMB2_02 ||
\t\t     (smb2cli_session_get_flags(session) &
\t\t      (SMB2_SESSION_FLAG_IS_GUEST | SMB2_SESSION_FLAG_IS_NULL)))) {
\t\t\tif (session != NULL &&
\t\t\t    smbXcli_conn_protocol(state->cli->conn) >= PROTOCOL_SMB2_02) {
\t\t\t\tfprintf(stderr, "SB_SMB_GUEST_REJECTED\\n");
\t\t\t}
\t\t\ttevent_req_nterror(req, NT_STATUS_LOGON_FAILURE);
\t\t\treturn;
\t\t}

""")]),
    }
    pending = {}
    for name, (digest, edits) in changes.items():
        path = root / name
        raw = path.read_bytes()
        if hashlib.sha256(raw).hexdigest() != digest:
            raise ValueError("Unexpected Samba source: " + name)
        text = raw.decode()
        for anchor, addition in edits:
            if text.count(anchor) != 1:
                raise ValueError("Unexpected Samba patch anchor: " + anchor)
            text = text.replace(anchor, addition + anchor)
        pending[path] = text.encode()
    for path, data in pending.items():
        path.write_bytes(data)


if __name__ == "__main__":
    apply(Path(sys.argv[1]))
