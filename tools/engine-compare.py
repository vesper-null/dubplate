#!/usr/bin/env python3
"""Compare Engine DJ libraries made by libdjinterop (tools/engine-check.cpp create) and by dubplate
(cargo test write_libdjinterop_reference -- --ignored), version by version: the schema, every row
and every blob (decompressed), leaving out ids and times that differ on every run.

  engine-compare.py REF_DIR MINE_DIR [VERSION ...]   (each dir holds VERSION/Database2/m.db)
"""
import sqlite3, sys, zlib
VOL = {'uuid','databaseUuid','originDatabaseUuid','dateAdded','lastEditTime','currentPlayedIndiciator'}
def load(p):
    db = sqlite3.connect(p)
    master = [r for r in db.execute("select type,name,tbl_name,sql from sqlite_master where name!='sqlite_sequence' order by type,name")]
    data = {}
    for (t,) in db.execute("select name from sqlite_master where type='table' and name!='sqlite_sequence'"):
        cols = [r[1] for r in db.execute(f"pragma table_info('{t}')")]
        rows = []
        for r in db.execute(f"select * from '{t}' order by rowid"):
            d = {}
            for c, v in zip(cols, r):
                if c in VOL: continue
                if isinstance(v, bytes) and c != 'loops':
                    try: v = ('z', zlib.decompress(v[4:]).hex(), int.from_bytes(v[:4],'big'))
                    except Exception: v = ('raw', v.hex())
                elif isinstance(v, bytes): v = ('raw', v.hex())
                d[c] = v
            rows.append(d)
        data[t] = rows
    return master, data
REF, MINE = sys.argv[1], sys.argv[2]
for v in sys.argv[3:] or ["2.18.0", "2.20.1", "2.20.2", "2.20.3", "2.21.0", "2.21.1", "2.21.2", "3.0.0"]:
    rm, rd = load(f'{REF}/{v}/Database2/m.db'); mm, md = load(f'{MINE}/{v}/Database2/m.db')
    probs = []
    if rm != mm: probs.append(f'schema differs: {set(rm) ^ set(mm)}')
    for t in sorted(set(rd) | set(md)):
        a, b = rd.get(t, []), md.get(t, [])
        if len(a) != len(b): probs.append(f'{t}: {len(a)} rows vs {len(b)}'); continue
        for i, (x, y) in enumerate(zip(a, b)):
            for c in sorted(set(x) | set(y)):
                if x.get(c) != y.get(c):
                    xs, ys = str(x.get(c)), str(y.get(c))
                    k = next((j for j in range(min(len(xs), len(ys))) if xs[j] != ys[j]), 0)
                    probs.append(f'{t}[{i}].{c}: ref {xs[max(0,k-20):k+40]} | mine {ys[max(0,k-20):k+40]}')
    print(v, 'SAME' if not probs else f'{len(probs)} differences'); [print('   ', p) for p in probs[:12]]
