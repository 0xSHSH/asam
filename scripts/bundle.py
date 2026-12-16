"""Size of unique Next static JS chunks on disk and gzip-compressed independently."""
from pathlib import Path
import gzip
files=list(Path('frontend/.next/static').rglob('*.js'))
if not files: raise SystemExit('Build frontend first')
print(len(files),'JS files,',sum(f.stat().st_size for f in files),'bytes,',sum(len(gzip.compress(f.read_bytes(),mtime=0)) for f in files),'gzip bytes')
