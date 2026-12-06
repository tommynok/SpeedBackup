"""Run on a connected Android test phone: python tests/transfer_link_test.py SERIAL.
No root, network requests, or changes to device settings.
"""
import pathlib
import subprocess
import sys

SOURCE = (pathlib.Path(__file__).resolve().parents[1] / "tools/tools.sh").read_text(encoding="utf8")


def function(name):
    pos = SOURCE.index("\n" + name + "() {") + 1
    return SOURCE[pos:SOURCE.index("\n}", pos) + 2] + "\n"


SCRIPT = r'''
set -e
tmp=$(mktemp -d /data/local/tmp/sb-link.XXXXXXXX)
cd "$tmp"
trap 'rm -f "$tmp"/webdav_daemon_info.log "$tmp"/remote_smb_write_precheck.log; rmdir "$tmp"' EXIT
_speed_debug_log_path(){ echo "$tmp/$1"; }
_speed_debug_log(){ :; }
_remote_raw_log_path_set(){ _REMOTE_RAW_LOG_PATH="$tmp/$1"; }
_smb_session_prepare(){ :; }
_smb_safe_component(){ :; }
_smb_reject_unsafe_path(){ :; }
_smb_cmd_common(){ echo 'NT_STATUS_ACCESS_DENIED making remote directory \Backup_zstd_0'; echo 'password=sample-secret'; return 0; }
remote_type=smb
SMB_SESSION_BASE=Backup_zstd_0
_BACKUP_DIRNAME_CACHED=Backup_zstd_0
TMPDIR="$tmp"
if remote_smb_write_precheck; then exit 10; fi
grep -q 'stage=mkdir rc=0 reason=output_match' remote_smb_write_precheck.log
grep -q NT_STATUS_ACCESS_DENIED remote_smb_write_precheck.log
if grep -q sample-secret remote_smb_write_precheck.log; then exit 11; fi
if _smb_output_has_error 'NT_STATUS_OBJECT_NAME_COLLISION making remote directory \Backup_zstd_0'; then exit 12; fi
events(){
    { cat; echo __complete__; } | _transfer_link_events wlan2 12:34:56:78:90:ab 100 105
}
e=$(print -r -- '98.1 I hostapd : wlan2: AP-DISABLED
101.1 I hostapd : wlan20: AP-DISABLED
102.1 I hostapd : wlan2: AP-STA-DISCONNECTED 12:34:56:78:90:ac' | events)
[[ "$e" = 'none_seen none_seen none_seen' ]] || exit 13
e=$(print -r -- '101.1 I hostapd : wlan2: AP-STA-DISCONNECTED 12:34:56:78:90:ab
102.1 I hostapd : wlan2: AP-STA-CONNECTED 12:34:56:78:90:ab
103.1 I hostapd : wlan2: AP-DISABLED
104.1 I hostapd : wlan2: AP-ENABLED' | events)
[[ "$e" = 'restarted rejoined none_seen' ]] || exit 14
e=$(print -r -- '101.1 I hostapd : wlan2: AP-DISABLED' | _transfer_link_events wlan2 '' 100 105)
[[ -z "$e" ]] || exit 15
print -r -- 'WEBDAV_STREAM_BEGIN tag=wdavstream-1 rel=a b.tar target=tmp
WEBDAV_STREAM_FAIL tag=wdavstream-1 kind=remote_reset tcpFirst=rx_rst rel=a b.tar target=tmp http=0' >webdav_daemon_info.log
r=$(_webdav_stream_last_fail_summary 'a b.tar')
[[ "$r" = *tcpFirst=rx_rst* ]] || exit 16
echo 'WEBDAV_STREAM_BEGIN tag=wdavstream-2 rel=a b.tar target=tmp2' >>webdav_daemon_info.log
if _webdav_stream_last_fail_summary 'a b.tar'; then exit 17; fi
echo PASS
'''

if __name__ == "__main__":
    body = "".join(function(n) for n in [
        "_transfer_link_events", "_webdav_stream_last_fail_summary",
        "_smb_mkdirs_script_append", "_smb_output_has_error", "remote_smb_write_precheck",
    ]) + SCRIPT
    subprocess.run(["adb", "-s", sys.argv[1], "shell", "-T", "sh"],
                   input=body.encode("utf8"), check=True)
