"""Query runtime/dump.cs: print instance fields (and optionally methods) of classes.
usage: dumpq.py DUMP [--methods] [--grep REGEX] CLASS...
CLASS may be a regex matched against the full class name (anchored)."""
import re, sys

args = sys.argv[1:]
dump = args.pop(0)
methods = '--methods' in args
if methods:
    args.remove('--methods')
grep = None
if '--grep' in args:
    i = args.index('--grep'); grep = re.compile(args[i + 1]); del args[i:i + 2]
pats = [re.compile(a + r'$') for a in args]

cls = None
buf = []
def flush():
    if cls and any(p.match(cls) for p in pats):
        print(header)
        for l in buf:
            if grep and not grep.search(l):
                continue
            print(l)
        print()

header = ''
for line in open(dump, encoding='utf-8', errors='replace'):
    m = re.match(r'^(class|struct|enum|interface) (\S+)', line)
    if m:
        flush()
        cls = m.group(2); header = line.rstrip(); buf = []
        continue
    if cls is None:
        continue
    l = line.rstrip()
    if '// RVA' in l or 'abstract/generic' in l:
        if methods:
            buf.append(l)
    elif l.strip().startswith(('{', '}')) or not l.strip() or l.startswith('// klass'):
        pass
    elif ' static ' not in ' ' + l.strip() or methods:
        buf.append(l)
flush()
