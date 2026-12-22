"""Apply to the pinned Android Samba build kit before building smbclient."""
import json, sys
from pathlib import Path
kit = Path(sys.argv[1]) / 'tools/samba_android'
script = kit / 'patch-samba.py'
manifest = kit / 'patch-manifest.json'
m = json.loads(manifest.read_text('utf8'))
name = 'source3/client/client.c'
old = '6f16ade570858176399d7e8fd94f51a3ed2bc6cc908251f6b8815448e207a31b'
new = '1f3c600663bda073f210ca842e42fde739135a2807ea9b61f53c7e7744a705af'
if m['files'][name]['patched'] == new and new in script.read_text('utf8'):
    sys.exit(0)
if m['files'][name]['patched'] != old:
    raise SystemExit('Unexpected Samba client patch baseline')
s = script.read_text('utf8')
anchor = 'if hashlib.sha256((Path(sys.argv[1]) / "source3/client/client.c").read_bytes()).hexdigest() != direct_client_hash:'
if s.count(anchor) != 1:
    raise SystemExit('Missing client patch guard')
s = s.replace(anchor, anchor.replace('!= direct_client_hash', f'not in (direct_client_hash, "{new}")'))
s += '\n# Keep routine output available at -d 2. Preserve failures and listing data.\n'
for a, b in [
    ('DEBUG(1,("getting file %s', 'DEBUG(2,("getting file %s'),
    ('DEBUG(1,("putting file %s', 'DEBUG(2,("putting file %s'),
    ('DEBUG(1,("(%3.1f KiloBytes/sec)', 'DEBUG(2,("(%3.1f KiloBytes/sec)'),
    ('DEBUG(1,("(%3.1f kB/s)', 'DEBUG(2,("(%3.1f kB/s)'),
    ('d_printf("SMB1 disabled -- no workgroup available\\n");', 'DEBUG(2, ("SMB1 disabled -- no workgroup available\\n"));'),
]:
    s += f'apply_exact_patch({name!r}, {a!r}, {b!r}, "Smbclient routine output")\n'
m['files'][name]['patched'] = new
script.write_text(s, 'utf8', newline='\n')
manifest.write_text(json.dumps(m, indent=2) + '\n', 'utf8', newline='\n')
