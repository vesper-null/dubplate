#!/usr/bin/env python3
"""A whole-library check of dubplate's tag writer, against an independent reader (mutagen).

For every song under the folders given, a trimmed copy (its tags and the start and end of its sound)
is made in ~/.cache/dubplate-tag-check, dubplate writes all nine fields on it (and a cover, with
`art`) and undoes that, and mutagen and ffmpeg check what changed: only those fields, the sound the
same, Undo back to the same bytes. Library files are only read, never written.

  pip install mutagen            (ffmpeg on the PATH too)
  TAG_CHECK_ROOTS=~/Music python3 tools/tag-check.py run OUT.jsonl [art] [limit] [mp3,flac,...]
  python3 tools/tag-check.py summary OUT.jsonl

TAG_CHECK_LIST=file: test the songs listed in it (one path a line) instead.
"""
import os, sys, json, shutil, struct, subprocess, hashlib, random, traceback, collections
import mutagen
from mutagen.id3 import ID3
from mutagen.flac import FLAC
from mutagen.mp4 import MP4
from mutagen.wave import WAVE
from mutagen.aiff import AIFF

def summary(path):
    """what a run found: counts, why songs were refused, and each kind of difference once"""
    c = collections.Counter(); why = collections.Counter(); errs = collections.Counter(); ex = {}
    for l in open(path):
        d = json.loads(l)
        if d['r'] in ('HARNESS', 'copyfail'):
            print(d['r'], str(d)[:1500]); continue
        c[(d.get('ext'), d['r'], 'ERR' if d.get('errs') else '', d.get('undo') if d.get('undo') != 'ok' else '')] += 1
        if d['r'] == 'refused':
            w = d.get('why', '')[:90]; why[(d['ext'], w)] += 1; ex.setdefault(('why', w), d['src'])
            if not d.get('untouched'):
                print('REFUSED BUT TOUCHED', d['src'])
        for e in d.get('errs') or []:
            k = (d['ext'], e[:70]); errs[k] += 1; ex.setdefault(k, (d['src'], e[:700]))
        if d.get('undo') not in (None, 'ok'):
            print('UNDO FAIL', d['src'], d['undo'][:200])
        if d.get('same_bytes') is False:
            c[(d.get('ext'), 'undo not byte for byte')] += 1
    for k, v in sorted(c.items(), key=lambda x: -x[1]):
        print(v, k)
    print('-- refusals')
    for k, v in why.most_common(30):
        print(v, k, ex[('why', k[1])][-80:])
    print('-- check errors')
    for k, v in errs.most_common(40):
        print(v, k, '\n    ', str(ex[k])[:900])

if len(sys.argv) < 3 or sys.argv[1] not in ('run', 'summary'):
    sys.exit(__doc__)
if sys.argv[1] == 'summary':
    summary(sys.argv[2])
    sys.exit()
OUT = sys.argv[2]
ART = len(sys.argv) > 3 and sys.argv[3] == 'art'
LIMIT = int(sys.argv[4]) if len(sys.argv) > 4 else 0
ONLY = set(sys.argv[5].split(',')) if len(sys.argv) > 5 else None
ROOTS = [os.path.expanduser(r) for r in os.environ.get('TAG_CHECK_ROOTS', '~/Music').split(os.pathsep) if r]
WORK = os.path.expanduser('~/.cache/dubplate-tag-check')
REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BATCH = 700
TAIL = 64 << 10
NEW = {'title': 'Différent Title ✓', 'artist': 'Test Artist ü', 'album': 'Test Album', 'albumartist': 'Test Album Artist',
       'genre': 'Test Genre', 'year': '2021-02-03', 'track': '7/12', 'comment': 'dubplate test ✓', 'label': 'Test Label'}
VORBIS = [('title', ['TITLE']), ('artist', ['ARTIST']), ('album', ['ALBUM']), ('albumartist', ['ALBUMARTIST', 'ALBUM ARTIST']),
          ('genre', ['GENRE']), ('year', ['DATE', 'YEAR']), ('track', ['TRACKNUMBER']), ('comment', ['COMMENT', 'DESCRIPTION']),
          ('label', ['LABEL', 'ORGANIZATION', 'PUBLISHER'])]
TOGETHER = {'year', 'albumartist'}
PIC = None  # the harness's cover, learned from the first written file

def syncsafe(b):
    n = 0
    for x in b:
        n = (n << 7) | (x & 0x7F)
    return n

def head_len(p, ext, size):
    with open(p, 'rb') as f:
        h = f.read(10)
        start = 0
        if h[:3] == b'ID3':
            start = 10 + syncsafe(h[6:10]) + (10 if h[5] & 0x10 else 0)
        if ext == 'mp3':
            return start + TAIL
        f.seek(start)
        if f.read(4) != b'fLaC':
            return None
        pos = start + 4
        while True:
            f.seek(pos)
            b = f.read(4)
            if len(b) < 4:
                return None
            pos += 4 + ((b[1] << 16) | (b[2] << 8) | b[3])
            if b[0] & 0x80:
                return pos + TAIL

def make_copy(src, dst, ext):
    size = os.path.getsize(src)
    if ext in ('mp3', 'flac'):
        n = head_len(src, ext, size)
        if n is not None and n + TAIL < size:
            with open(src, 'rb') as f, open(dst, 'wb') as o:
                o.write(f.read(n))
                f.seek(size - TAIL)
                o.write(f.read(TAIL))
            return
    shutil.copyfile(src, dst)

# ------------------------------------------------------------------ outside views (mutagen)

def textish(fr):
    k = fr.FrameID
    if hasattr(fr, 'text') and k not in ('USLT', 'SYLT'):
        extra = (getattr(fr, 'desc', None), getattr(fr, 'lang', None))
        return (k, extra, [str(t) for t in fr.text])
    if k == 'APIC':
        return (k, fr.desc, fr.type, fr.mime, hashlib.sha1(fr.data).hexdigest())
    return (k, repr(fr))

def id3_view(path, ext, as23=False):
    """the tag's frames as stored; with as23, an old-format (2.2) tag as mutagen makes it over in
    2.3 (dubplate writes a 2.2 tag as 2.3, so this is what to compare its change with)"""
    if ext == 'mp3':
        try:
            t = ID3(path, translate=False)
        except mutagen.id3.ID3NoHeaderError:
            return {'ver': None, 'frames': [], 'order': []}
        if as23 and t.version < (2, 3, 0):
            t.update_to_v23()
    else:
        # the id3 chunk itself, read without converting 2.3 frames
        import io
        with open(path, 'rb') as f:
            d = f.read()
        le = ext == 'wav'
        n = struct.unpack('<I' if le else '>I', d[4:8])[0]
        end, pos, body = min(8 + n, len(d)), 12, None
        while pos + 8 <= end:
            cn = struct.unpack('<I' if le else '>I', d[pos + 4:pos + 8])[0]
            if d[pos:pos + 4].lower() == b'id3 ':
                body = d[pos + 8:pos + 8 + cn]
            pos += 8 + cn + (cn & 1)
        if body is None:
            return {'ver': None, 'frames': [], 'order': []}
        t = ID3(fileobj=io.BytesIO(body), translate=False)
    frames = [(fr.HashKey, textish(fr)) for fr in t.values()]
    return {'ver': t.version[1], 'frames': sorted(frames, key=repr), 'order': frames}

YEARS3 = {'TYER', 'TDAT', 'TIME'}

def id3_changed_keys(view):
    """the frames dubplate replaces when every field changes (same rule as tagedit.rs)"""
    ids = {k.split(':')[0] for k, _ in view['frames']}
    if view['ver'] == 4:
        year = {'TDRC'} if ('TDRC' in ids or 'TYER' not in ids) else {'TYER'}
    else:
        year = YEARS3
    base = {'TIT2', 'TPE1', 'TALB', 'TPE2', 'TCON', 'TRCK', 'TPUB'} | year
    # the comment: no description, in the language of the first such one
    lang = None
    for k, v in view['order']:
        if k.startswith('COMM:') and v[1][0] == '':
            lang = v[1][1]
            break
    def changed(k, v):
        fid = k.split(':')[0]
        if fid in base:
            return True
        if fid == 'COMM' and v[1][0] == '' and (lang is None or v[1][1] == lang):
            return True
        if ART and fid == 'APIC' and v[2] in (0, 3):
            return True
        return False
    return changed

def check_id3(orig, w, back, ext):
    a, b, c = id3_view(orig, ext), id3_view(w, ext), id3_view(back, ext)
    errs = []
    # an old-format (2.2) tag comes out as 2.3: compared with mutagen's own 2.3 of it
    a23 = id3_view(orig, ext, as23=True) if a['ver'] == 2 else a
    if a['ver'] is not None and b['ver'] != (3 if a['ver'] == 2 else a['ver']):
        errs.append(f"version {a['ver']} -> {b['ver']}")
    ch = id3_changed_keys(a23) if a['ver'] is not None else (lambda k, v: True)
    ka = [x for x in a23['frames'] if not ch(*x)]
    kb = [x for x in b['frames'] if not ch(*x)]
    if ka != kb:
        lost = [x for x in ka if x not in kb][:3]
        added = [x for x in kb if x not in ka][:3]
        errs.append(f'other frames differ: lost {str(lost)[:300]} added {str(added)[:300]}')
    got = {}
    for k, v in b['frames']:
        got.setdefault(k.split(':')[0], []).append(v)
    def text(fid):
        return [v[2] for v in got.get(fid, [])]
    for fid, want in (('TIT2', NEW['title']), ('TPE1', NEW['artist']), ('TALB', NEW['album']), ('TPE2', NEW['albumartist']),
                      ('TCON', NEW['genre']), ('TRCK', NEW['track']), ('TPUB', NEW['label'])):
        if text(fid) != [[want]]:
            errs.append(f'{fid} reads {str(text(fid))[:120]}')
    comms = [v for v in got.get('COMM', []) if v[1][0] == '' and v[2] == [NEW['comment']]]
    if len(comms) != 1:
        errs.append(f"new comment not found once: {str(got.get('COMM'))[:200]}")
    ver = b['ver']
    if ver == 4 and a['ver'] == 4:
        yk = 'TDRC' if text('TDRC') or not text('TYER') else 'TYER'
        if text(yk) != [['2021-02-03']]:
            errs.append(f'year {yk} reads {text(yk)}')
    elif ver == 3 or a['ver'] is None:
        if text('TYER') != [['2021']] or text('TDAT') != [['0302']]:
            errs.append(f"2.3 year reads TYER {text('TYER')} TDAT {text('TDAT')}")
    if ART:
        pics = [v for v in got.get('APIC', []) if v[2] in (0, 3)]
        if len(pics) != 1 or pics[0][2] != 3:
            errs.append(f'cover pictures: {pics}')
    if c != a:
        lost = [x for x in a['frames'] if x not in c['frames']][:3]
        added = [x for x in c['frames'] if x not in a['frames']][:3]
        errs.append(f"UNDO differs: ver {a['ver']}->{c['ver']} n {len(a['frames'])}->{len(c['frames'])} lost {str(lost)[:300]} added {str(added)[:300]}")
    return errs

def flac_parts(path):
    with open(path, 'rb') as f:
        d = f.read()
    start = 0
    if d[:3] == b'ID3':
        start = 10 + syncsafe(d[6:10]) + (10 if d[5] & 0x10 else 0)
    pos = start + 4
    blocks = []
    while True:
        t, n = d[pos] & 0x7F, (d[pos + 1] << 16) | (d[pos + 2] << 8) | d[pos + 3]
        last = d[pos] & 0x80
        blocks.append((t, d[pos + 4:pos + 4 + n]))
        pos += 4 + n
        if last:
            break
    return d[:start], blocks, d[pos:]

def flac_view(path):
    m = FLAC(path)
    tags = [(k, v) for k, v in (m.tags or [])]
    vendor = m.tags.vendor if m.tags is not None else None
    pics = [(p.type, p.mime, p.desc, hashlib.sha1(p.data).hexdigest()) for p in m.pictures]
    before, blocks, audio = flac_parts(path)
    other = sorted((t, hashlib.sha1(b).hexdigest()) for t, b in blocks if t not in (1, 4, 6))
    return {'tags': tags, 'vendor': vendor, 'pics': pics, 'other': other, 'before': hashlib.sha1(before).hexdigest(),
            'audio': hashlib.sha1(audio).hexdigest(), 'ncomment': sum(1 for t, _ in blocks if t == 4)}

def check_flac(orig, w, back):
    a, b, c = flac_view(orig), flac_view(w), flac_view(back)
    errs = []
    for k in ('before', 'audio', 'other'):
        if a[k] != b[k]:
            errs.append(f'{k} changed')
    if a['vendor'] is not None and a['vendor'] != b['vendor']:
        errs.append('vendor changed')
    keys = [k.upper() for k, _ in a['tags']]
    # (the same rule as tagedit.rs: a year and an album artist under every name the song has,
    # the other fields under the name they're read from)
    taken = {}
    for f, names in VORBIS:
        have = [n for n in names if n in keys]
        taken[f] = have if f in TOGETHER and have else [next((n for n in names if n in keys), names[0])]
    act = {k for ks in taken.values() for k in ks}
    ka = sorted((k.upper(), v) for k, v in a['tags'] if k.upper() not in act)
    kb = sorted((k.upper(), v) for k, v in b['tags'] if k.upper() not in act)
    if ka != kb:
        errs.append(f'other comments differ: lost {[x for x in ka if x not in kb][:3]} added {[x for x in kb if x not in ka][:3]}')
    for f, ks in taken.items():
        for key in ks:
            # a YEAR beside a DATE: the year only
            want = NEW[f][:4] if key == 'YEAR' and 'DATE' in ks else NEW[f]
            got = [v for k, v in b['tags'] if k.upper() == key]
            if got != [want]:
                errs.append(f'{key} reads {got}')
    if ART:
        po = [p for p in a['pics'] if p[0] not in (0, 3)]
        pn = [p for p in b['pics'] if p[0] not in (0, 3)]
        covers = [p for p in b['pics'] if p[0] in (0, 3)]
        if sorted(po) != sorted(pn) or len(covers) != 1 or covers[0][0] != 3:
            errs.append(f"pictures: {a['pics']} -> {b['pics']}")
    elif a['pics'] != b['pics']:
        errs.append('pictures changed')
    ca = {k: v for k, v in c.items()}
    aa = {k: v for k, v in a.items()}
    # the undo: every comment back (order may differ), pictures, blocks, sound
    ca['tags'] = sorted((k.upper(), v) for k, v in c['tags'])
    aa['tags'] = sorted((k.upper(), v) for k, v in a['tags'])
    if ca != aa:
        diff = [k for k in aa if aa[k] != ca[k]]
        detail = ''
        if 'tags' in diff:
            detail = f" lost {[x for x in aa['tags'] if x not in ca['tags']][:3]} added {[x for x in ca['tags'] if x not in aa['tags']][:3]}"
        errs.append(f'UNDO differs in {diff}{detail}')
    return errs

MP4KEYS = {'\xa9nam', '\xa9ART', '\xa9alb', 'aART', '\xa9gen', 'gnre', '\xa9day', 'trkn', '\xa9cmt', '----:com.apple.iTunes:LABEL'}

def mp4_view(path):
    m = MP4(path)
    t = m.tags or {}
    out = {}
    for k, v in t.items():
        if not isinstance(v, list):
            v = [v]
        # an empty atom holds nothing (lofty drops them): as none
        if all((isinstance(x, (bytes, bytearray, str)) and len(x) == 0) for x in v):
            continue
        out[k] = [hashlib.sha1(bytes(x)).hexdigest() if isinstance(x, (bytes, bytearray)) or k == 'covr' else repr(x) for x in v]
    return out

def audio_md5(path):
    r = subprocess.run(['ffmpeg', '-v', 'error', '-i', path, '-map', '0:a', '-f', 'md5', '-'], capture_output=True, text=True)
    return r.stdout.strip() or ('ERR ' + r.stderr[:100])

def check_mp4(orig, w, back):
    a, b, c = mp4_view(orig), mp4_view(w), mp4_view(back)
    errs = []
    ch = MP4KEYS | ({'covr'} if ART else set())
    ka = {k: v for k, v in a.items() if k not in ch}
    kb = {k: v for k, v in b.items() if k not in ch}
    if ka != kb:
        errs.append(f'other atoms differ: {[k for k in set(ka) | set(kb) if ka.get(k) != kb.get(k)][:5]}')
    m = MP4(w).tags
    for k, f in (('\xa9nam', 'title'), ('\xa9ART', 'artist'), ('\xa9alb', 'album'), ('aART', 'albumartist'), ('\xa9gen', 'genre'),
                 ('\xa9day', 'year'), ('\xa9cmt', 'comment')):
        if m.get(k) != [NEW[f]]:
            errs.append(f'{k} reads {m.get(k)}')
    if m.get('trkn') != [(7, 12)]:
        errs.append(f"trkn reads {m.get('trkn')}")
    lab = m.get('----:com.apple.iTunes:LABEL')
    if not lab or bytes(lab[0]).decode('utf-8', 'replace') != NEW['label']:
        errs.append(f'LABEL reads {lab}')
    ma, mb, mc = audio_md5(orig), audio_md5(w), audio_md5(back)
    if not (ma == mb == mc):
        errs.append(f'decoded sound differs: {ma} {mb} {mc}')
    if c != a:
        errs.append(f'UNDO differs: {[k for k in set(a) | set(c) if a.get(k) != c.get(k)][:5]}')
    # the order of the atoms kept (ffmpeg reads iTunSMPB for the sound only before the cover)
    oa = [k for k in MP4(orig).tags.keys() if k not in ch and k in b]
    ob = [k for k in MP4(w).tags.keys() if k not in ch and k in a]
    if oa != ob:
        errs.append(f'atom order changed: {oa[:8]} -> {ob[:8]}')
    ka_ = [k for k in MP4(orig).tags.keys() if k in a]
    kc_ = [k for k in MP4(back).tags.keys() if k in c]
    if ka_ != kc_:
        errs.append(f'UNDO atom order differs: {ka_} -> {kc_}')
    return errs

def riff_rest(path, ext):
    with open(path, 'rb') as f:
        d = f.read()
    le = ext == 'wav'
    n = struct.unpack('<I' if le else '>I', d[4:8])[0]
    end = min(8 + n, len(d))
    pos, out = 12, []
    while pos + 8 <= end:
        cn = struct.unpack('<I' if le else '>I', d[pos + 4:pos + 8])[0]
        if d[pos:pos + 4].lower() != b'id3 ':
            out.append((d[pos:pos + 4], hashlib.sha1(d[pos + 8:pos + 8 + cn]).hexdigest()))
        pos += 8 + cn + (cn & 1)
    return out, hashlib.sha1(d[end:]).hexdigest(), d[8:12]

def sound_same(orig, w, ext):
    if ext == 'mp3':
        def rest(p):
            with open(p, 'rb') as f:
                d = f.read()
            if d[:3] == b'ID3':
                d = d[10 + syncsafe(d[6:10]) + (10 if d[5] & 0x10 else 0):]
            return d
        return rest(orig) == rest(w)
    return riff_rest(orig, ext) == riff_rest(w, ext)

# ------------------------------------------------------------------ the run

def all_files():
    if os.environ.get('TAG_CHECK_LIST'):
        return [l for l in open(os.environ['TAG_CHECK_LIST']).read().splitlines() if l]
    out = []
    for root in ROOTS:
        for d, _, fs in os.walk(root):
            for f in fs:
                ext = f.rsplit('.', 1)[-1].lower()
                if ext in ('mp3', 'flac', 'wav', 'aif', 'aiff', 'm4a') and (ONLY is None or ext in ONLY):
                    out.append(os.path.join(d, f))
    out.sort()
    return out

def run_batch(batch, n0, res):
    bdir = os.path.join(WORK, 'b')
    shutil.rmtree(bdir, ignore_errors=True)
    os.makedirs(os.path.join(bdir, 'orig'))
    os.makedirs(os.path.join(bdir, 'work'))
    paths = {}
    for i, src in enumerate(batch):
        ext = src.rsplit('.', 1)[-1].lower()
        o = os.path.join(bdir, 'orig', f'{n0 + i}.{ext}')
        try:
            make_copy(src, o, ext)
        except Exception as e:
            res.write(json.dumps({'src': src, 'r': 'copyfail', 'why': repr(e)}) + '\n')
            continue
        wk = os.path.join(bdir, 'work', f'{n0 + i}.{ext}')
        shutil.copyfile(o, wk)
        paths[wk] = (src, o, ext)
    lst = os.path.join(bdir, 'list.txt')
    with open(lst, 'w') as f:
        f.write('\n'.join(paths))
    env = dict(os.environ, DUBPLATE_DIFF=lst)
    if ART:
        env['DUBPLATE_DIFF_ART'] = '1'
    r = subprocess.run(['cargo', 'test', '--release', '-q', 'tagedit::tests::differential', '--', '--ignored', '--nocapture'],
                       cwd=REPO, env=env, capture_output=True, text=True)
    seen = set()
    for line in r.stdout.splitlines():
        if not line.startswith('DIFF '):
            continue
        d = json.loads(line[5:])
        wk = d['p']
        seen.add(wk)
        src, o, ext = paths[wk]
        d['src'] = src
        d['ext'] = ext
        if d['r'] == 'ok':
            try:
                if ext == 'flac':
                    errs = check_flac(o, wk + '.w', wk)
                elif ext == 'm4a':
                    errs = check_mp4(o, wk + '.w', wk)
                else:
                    errs = check_id3(o, wk + '.w', wk, ext)
                    if not sound_same(o, wk + '.w', ext):
                        errs.append('SOUND changed')
            except Exception as e:
                errs = ['checker error: ' + ''.join(traceback.format_exception_only(e)).strip()[:300]]
            d['errs'] = errs
        res.write(json.dumps(d, ensure_ascii=False) + '\n')
    missing = [p for p in paths if p not in seen]
    if missing or r.returncode != 0:
        res.write(json.dumps({'r': 'HARNESS', 'code': r.returncode, 'missing': len(missing), 'first': missing[:2],
                              'stderr': r.stderr[-1500:]}) + '\n')
    res.flush()

def main():
    files = all_files()
    if LIMIT:
        random.seed(7)
        files = sorted(random.sample(files, min(LIMIT, len(files))))
    os.makedirs(WORK, exist_ok=True)
    with open(OUT, 'a') as res:
        for i in range(0, len(files), BATCH):
            run_batch(files[i:i + BATCH], i, res)
            print(f'{min(i + BATCH, len(files))}/{len(files)}', flush=True)
    shutil.rmtree(os.path.join(WORK, 'b'), ignore_errors=True)

main()
