# Exact-once multi-edit for one file, with NO escaping problems: the edits are read verbatim from
# stdin, so backslashes, \n, \t, quotes and braces in Rust code are taken literally.
#
# usage (Git Bash; the quoted 'EOF' keeps the shell from touching the text):
#   python -I tools/pyedit.py path/to/file.rs <<'EOF'
#   @@@ OLD
#   exact text to find (must occur exactly once)
#   @@@ NEW
#   replacement text
#   @@@ END
#   @@@ OLD
#   ...next edit...
#   @@@ END
#   EOF
#
# Every OLD must occur exactly once in the file as it stands when that edit is applied; if any edit
# fails, NOTHING is written (all or nothing, so a half-applied patch can never be rerun by mistake).
# Line endings: the file's own newline style is kept. A trailing newline right before "@@@ NEW" /
# "@@@ END" is not part of the block.
import sys

path = sys.argv[1]
raw = sys.stdin.read().replace("\r\n", "\n")
edits = []
mode = None
old, new = [], []
for line in raw.split("\n"):
    if line == "@@@ OLD":
        mode, old, new = "old", [], []
    elif line == "@@@ NEW":
        mode = "new"
    elif line == "@@@ END":
        edits.append(("\n".join(old), "\n".join(new)))
        mode = None
    elif mode == "old":
        old.append(line)
    elif mode == "new":
        new.append(line)
if not edits:
    sys.exit("no edits found (blocks are @@@ OLD / @@@ NEW / @@@ END)")

with open(path, "rb") as f:
    data = f.read().decode("utf-8")
crlf = "\r\n" in data
text = data.replace("\r\n", "\n")
for i, (o, n) in enumerate(edits, 1):
    c = text.count(o)
    if c != 1:
        first = o.strip().splitlines()[0] if o.strip() else "(empty)"
        sys.exit(f"edit {i}: OLD occurs {c} times (must be exactly 1); nothing written. First line: {first!r}")
    text = text.replace(o, n)
if crlf:
    text = text.replace("\n", "\r\n")
with open(path, "wb") as f:
    f.write(text.encode("utf-8"))
print(f"{path}: {len(edits)} edit(s) applied")
