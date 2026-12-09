"""Exercise production App/Media upload selection and preview receipts."""
from pathlib import Path
import re
import shutil
import subprocess
import unittest

ROOT = Path(__file__).resolve().parents[1]
BASH = shutil.which("bash") or "C:/Program Files/Git/bin/bash.exe"
src=(ROOT / 'tools/tools.sh').read_text(encoding='utf8')
f='\n'.join(re.search(r'(?ms)^'+n+r'\(\) \{\n.*?^\}$',src)[0] for n in ['_speedbackup_sidecar_upload_skip_path','_stage_nonstream_metadata','_remote_filter_sidecar_upload_list','_nonstream_metadata_reset','_appdetails_bundle_publish_nonstream'])
t=r"""
set -e
TMPDIR=$(mktemp -d)
trap 'rm -rf "$TMPDIR"' EXIT
Backup="$TMPDIR/root"
mkdir -p "$Backup/App A" "$Backup/Media"
echo '{}' > "$Backup/App A/app_details.json"
touch "$Backup/App A/data.tar" "$Backup/Media/app_details.json"
_remote_download_item_safe(){ test "$2" = 'App A'; }
_speed_debug_log(){ :; }
_sb_println(){ printf '%s\n' "$1"; }
for REMOTE_TRIGGER in 0 1; do
_nonstream_metadata_reset
find "$Backup" -type f > "$TMPDIR/list"
_remote_filter_sidecar_upload_list "$TMPDIR/list"
test "$(wc -l < "$TMPDIR/list")" -eq 2
grep -Fxq "$Backup/Media/app_details.json" "$TMPDIR/list"
grep -Fxq "$Backup/App A/data.tar" "$TMPDIR/list"
grep -Fxq 'App A/app_details.json' "$TMPDIR/.nonstream_metadata_uploaded"
if test "$REMOTE_TRIGGER" = 1; then cmp "$TMPDIR/.nonstream_metadata_saved/App A/app_details.json" "$Backup/App A/app_details.json"; else test ! -e "$TMPDIR/.nonstream_metadata_saved"; fi
_nonstream_metadata_reset
test ! -e "$TMPDIR/.nonstream_metadata_uploaded"
done
remote_type=webdav
remote_list_files(){ exit 19; }
echo Media/probe.tar > "$TMPDIR/.nonstream_uploaded_files"
_appdetails_bundle_publish_nonstream
touch "$TMPDIR/.nonstream_metadata_upload_failed"
if _appdetails_bundle_publish_nonstream; then exit 20; fi
_nonstream_metadata_reset
_BACKUP_DIRNAME_CACHED=Fixture
SB_TAB=$(printf '\t')
remote_list_files(){ echo 'App A/data.tar'; }
_remote_filelist_context_write(){ :; }
_appdetails_bundle_seed_state_reset(){ :; }
_appdetails_bundle_seed_state_set(){ :; }
_appdetails_bundle_rel(){ echo app_details_bundle.tar.zst; }
_appdetails_bundle_legacy_rel(){ echo app_details_bundle.tar; }
_stream_download(){ echo unexpected-get > "$TMPDIR/network"; return 1; }
echo 'App A/app_details.json' > "$TMPDIR/.nonstream_metadata_uploaded"
rm "$TMPDIR/.nonstream_metadata_saved/App A/app_details.json"
if _appdetails_bundle_publish_nonstream; then exit 21; fi
test ! -e "$TMPDIR/network"
"""

class IndexSelection(unittest.TestCase):
    def test_preview_and_upload(self):
        subprocess.run([BASH, "-s"], input=f+"\n"+t, encoding="utf8", check=True)


if __name__ == "__main__":
    unittest.main()
