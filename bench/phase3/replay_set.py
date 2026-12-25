#!/usr/bin/env python3
"""Build a replay set from a list, newest patch first, for comparing bodnuti
with what maintainers said.

For each single patch with a later revision and inline replies from
someone other than its author, writes the v1 mail as OUT/<n>.mbx and an
entry in OUT/set.json: the branch tip the patch was sent against, every
inline comment on an added line, and which of them the author acted on
in v2 (code changed within NEAR lines; train_data.py's rule). Mail is
untrusted: it only reaches git am in a throwaway worktree with hooks off.
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path

from train_data import NEAR, Tree, git, hunks, pairs


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--mirror", type=Path, required=True, help="public-inbox git mirror of the list")
    ap.add_argument("--repo", type=Path, required=True, help="clone of the list's repository")
    ap.add_argument("--list", required=True, help="the list's name, as set.json records it")
    ap.add_argument("--rev", default="origin/master")
    ap.add_argument("--since", required=True)
    ap.add_argument("--until", default="2100-01-01")
    ap.add_argument("--max", type=int, default=20)
    ap.add_argument("--out", type=Path, required=True)
    args = ap.parse_args()

    found = sorted(pairs(args.mirror, args.since, args.until), key=lambda p: p[1], reverse=True)
    args.out.mkdir(parents=True, exist_ok=True)
    tree, entries = Tree(args.repo), []
    try:
        for v1raw, date, v2raw, said, meta in found:
            if len(entries) == args.max:
                break
            base = git(args.repo, "rev-list", "-1", f"--before={date}", args.rev).stdout.decode().strip()
            c1 = base and tree.apply(base, v1raw)
            c2 = c1 and tree.apply(base, v2raw)
            if not c2:
                continue
            changed = hunks(args.repo, c1, c2)
            comments = [
                {"file": path, "line": line, "comment": msg,
                 "acted": any(p == path and abs(n - line) <= NEAR for p, n in changed)}
                for path, line, msg in said
            ]
            n = len(entries) + 1
            (args.out / f"{n}.mbx").write_bytes(b"From mboxrd@z Thu Jan  1 00:00:00 1970\n" + v1raw)
            entries.append({"n": n, "kind": "defect", "list": args.list, "base": base, "date": date,
                            "subject": meta["v1"], "v2": meta["v2"], "comments": comments,
                            "acted": [c for c in comments if c["acted"]]})
    finally:
        tree.close()
    (args.out / "set.json").write_text(json.dumps(entries, indent=1) + "\n")
    print(f"{len(entries)} patches, newest {entries[0]['date'] if entries else '-'}")


if __name__ == "__main__":
    main()
