"""Exercise the real config discovery, prescan cache and both tar producers."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

SOURCE = (Path(__file__).resolve().parents[1] / "tools/tools.sh").read_text(encoding="utf8")


def function(name):
    start = SOURCE.index("\n" + name + "() {") + 1
    return SOURCE[start:SOURCE.index("\n}", start)+2] + "\n"


class ConfigBackupTest(unittest.TestCase):
    def test_config(self):
        code = "".join(map(function, (
            "_backup_config_impl", "load_dir_size_map", "_decimal_add_uint_set",
            "_backup_local_dir_attempt", "_backup_stream_dir_attempt",
            "_backup_data_archive_stage", "_dir_size", "_backup_entry_call")))
        code += r"""
set -e
TMPDIR=$PWD
_speed_debug_log() { :; }
_backup_guard_abort_if_invalid() { :; }
_backup_entry_begin() { :; }
_backup_entry_fail() { event="failed:$2"; }
_backup_entry_event() { event="$1:$5"; }
_backup_hard_quiesce_stable_wait() { :; }
echo_log() { :; }
Set_back_1() { return 1; }
_archive_output_path() { echo test.tar; }
_stream_upload_with_receipt() { cat >stream.tar; }
calc_dir_size() { echo fallback >>calls; echo 5; }
tar_compress_dir() {
    local cd_to="$2" pack_name="$3" _comp=tar _raw_log=err _stream_raw_log=err out_base=local
    shift 3
    _backup_local_dir_attempt "$@" || return $?
    _backup_stream_dir_attempt "$@"
}
_backup_data_impl() {
    _dir_size "$name2" "$1" "$2"
    echo "$_DIR_SIZE_RET:$_cfg_fp" >actual
    _backup_data_archive_stage "$1" "$2" test
}
run() { _backup_entry_call "$kind" _backup_config_impl "$kind" "$base" "$prefix*" "$idx"; }
for kind in hma thanox; do
    if [[ $kind = hma ]]; then prefix=hide_my_applist_; idx=0; name2=org.frknkrc44.hma_oss
    else prefix=thanos; idx=1; name2=github.tornaco.android.thanos; fi
    base="$PWD/$kind"
    mkdir "$base"
    touch "$base/${prefix}file"
    run
    [[ $event = skipped:source_missing ]]
    a="$base/${prefix}a"; b="$base/${prefix}b space"
    mkdir -p "$a/cache" "$b/cache"
    touch "$a/a" "$b/b" "$b/cache/item"
    find() { echo "$a"; return 7; }
    rc=0; run || rc=$?
    [[ $rc = 7 && $event = failed:config_scan_failed ]]
    unset -f find
    printf '%s\t%s\t3000000000\n%s\t%s\t17\n' "$name2" "$kind" "$name2" "$kind" >.dir_sizes
    for fp in B C; do
        printf '%s\t%s\tstat-v1-A\t%s\n%s\t%s\tstat-v1-%s\t%s\n' "$name2" "$kind" "$a" "$name2" "$kind" "$fp" "$b" >.dir_fingerprints
        load_dir_size_map
        run
        [[ $(cat actual) = "3000000017:stat-v1-A+stat-v1-$fp" && ! -e calls ]]
        [[ ${#_cfg_extra[@]} = 0 ]]
        cmp local.tar stream.tar
        tar tf local.tar >list
        grep -Fxq "${prefix}a/a" list
        grep -Fxq "${prefix}b space/b" list
        if [[ $kind = hma ]]; then grep -q cache/item list
        else ! grep -q cache/item list || exit 21; fi
    done
    mv "$b" "$base/other"
    run
    [[ $(cat actual) = '5:' && $(cat calls) = fallback ]]
    rm calls
    tar tf local.tar >list
    if grep -q 'b space' list; then exit 22; fi
    tar() { return 2; }
    rc=0; run || rc=$?
    [[ $rc = 2 && $event = failed:entry_failed ]]
    unset -f tar
    rm calls
done
"""
        with tempfile.TemporaryDirectory() as tmp:
            shell = os.getenv("SB_TEST_SHELL") or shutil.which("bash")
            subprocess.run([shell, "-e"], input=code.encode(), cwd=tmp, check=True)


if __name__ == "__main__":
    unittest.main()
