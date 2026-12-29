#!/usr/bin/env python3
"""Larp'ın git'ini gerçek git ile karşılaştırır.

Aynı komutlar iki ayrı dizinde, birinde gerçek git, ötekinde `gitlarp`
(liblarp::git'in Linux'ta derlenen hali) ile çalıştırılır; sonunda depolar
aynı olmalıdır: işlemeler, dallar, hazırlık alanı ve dosyalar.

  python3 tools/gittest.py            durum karşılaştırması (make unit)
  python3 tools/gittest.py --metin    komutların yazdıkları da (git 2.43'e göre)
  python3 tools/gittest.py --rastgele 5000 [ilk tohum]
                                      rastgele birleştirmeler
"""
import difflib, http.server, os, random, shutil, subprocess, sys, tempfile, threading, urllib.parse

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
G = f"{ROOT}/tools/hosttest/target/x86_64-unknown-linux-gnu/release/gitlarp"
BASE = tempfile.mkdtemp(prefix="gittest-")
TEXT = "--metin" in sys.argv
CONF = "[user]\n\tname = Deneme\n\temail = d@example.org\n[init]\n\tdefaultBranch = main\n[core]\n\tquotePath = false\n[advice]\n\tdetachedHead = false\n\tskippedCherryPicks = false\n[protocol \"file\"]\n\tallow = always\n"
bad = tot = 0


class Pair:
    def __init__(s, name):
        s.name = name; s.d = []; s.t = 1700000000
        for w in "ab":
            d = f"{BASE}/{name}/{w}"; os.makedirs(d + "/ev"); os.makedirs(d + "/is"); open(d + "/ev/.gitconfig", "w").write(CONF); s.d.append(d)
        s.cwd = "is"
    def env(s, d, **kw):
        t = f"{s.t} +0300"
        e = {"HOME": d + "/ev", "PATH": os.environ["PATH"], "GIT_AUTHOR_DATE": t, "GIT_COMMITTER_DATE": t, "LC_ALL": "C.UTF-8", "TZ": "UTC", "GIT_CONFIG_NOSYSTEM": "1", "GIT_EDITOR": "true", "GIT_MERGE_AUTOEDIT": "no"}
        e.update({k: v.replace("@@", d) for k, v in kw.items()}); return e
    def norm(s, o, d, larp):
        return o.decode(errors="replace").replace("file://" + d, "@@").replace(d, "@@").replace(f"/{s.name}/{'ab'[larp]}/", "/@/")
    def sh(s, cmd):
        """Kabuk komutu, ikisinde de (git'siz)"""
        for d in s.d: subprocess.run(["bash", "-ec", cmd], cwd=f"{d}/{s.cwd}", env=s.env(d), check=True)
    def g(s, *a, same=TEXT, err=True, inp=None, tick=True, **kw):
        global bad, tot
        tot += 1
        if tick: s.t += 60
        r = []
        for w, d in zip(("git", G), s.d):
            args = [x.replace("@@", d) for x in a]
            p = subprocess.run([w, *args], cwd=f"{d}/{s.cwd}", env=s.env(d, **kw), input=inp, capture_output=True, timeout=120)
            o = s.norm(p.stdout, d, w != "git"); e = s.norm(p.stderr, d, w != "git")
            r.append((p.returncode, o, e))
        (c1, o1, e1), (c2, o2, e2) = r
        diff = []
        if (c1 == 0) != (c2 == 0): diff.append(f"çıkış {c1} ≠ {c2}: {e1.strip()[:300]!r} / {e2.strip()[:300]!r}")
        if same and "--graph" in a: o1, o2 = ("\n".join(l.rstrip() for l in o.split("\n")) for o in (o1, o2))
        if same and o1 != o2: diff += list(difflib.unified_diff(o1.splitlines(), o2.splitlines(), "git", "larp", lineterm="", n=1))[:30]
        if same and err == "strict" and e1 != e2: diff += list(difflib.unified_diff(e1.splitlines(), e2.splitlines(), "git-err", "larp-err", lineterm="", n=1))[:30]
        if diff:
            bad += 1; print(f"✗ [{s.name}] git {' '.join(a)}"); print("   " + "\n   ".join(diff))
        return r
    def state(s, what=""):
        """Depoların görünen hali aynı mı (ikisine de gerçek git bakar)"""
        global bad, tot
        tot += 1
        r = []
        for d in s.d:
            cmd = "git for-each-ref; git rev-parse -q --verify HEAD; git symbolic-ref -q HEAD; git ls-files -s; git status --porcelain -uall; git fsck --strict 2>&1 | grep -v 'dangling\\|invalid sha1 pointer 0000'; test -z \"$TEXT\" || git reflog 2>/dev/null; find . -path ./.git -prune -o -type f -print0 | sort -z | xargs -0 -r sha1sum; find . -path ./.git -prune -o -type l -printf '%p %l\\n' | sort; find . -path ./.git -prune -o -type f -perm -100 -print | sort"
            p = subprocess.run(["bash", "-c", cmd], cwd=f"{d}/{s.cwd}", env=s.env(d, TEXT="1" if TEXT else ""), capture_output=True)
            r.append(s.norm(p.stdout, d, d == s.d[1]))
        # git 2.48'den beri `fetch` de origin/HEAD yazar; eskisi gibi olan da doğru
        head = [l for l in r[0].splitlines(True) if "\trefs/remotes/origin/HEAD" in l]
        if head and "\trefs/remotes/origin/HEAD" not in r[1]: r[0] = r[0].replace(head[0], "", 1)
        if r[0] != r[1]:
            bad += 1; print(f"✗ [{s.name}] durum farklı {what}"); print("   " + "\n   ".join(list(difflib.unified_diff(r[0].splitlines(), r[1].splitlines(), "git", "larp", lineterm="", n=1))[:14]))

def count(ok, what):
    global bad, tot
    tot += 1
    if not ok:
        bad += 1; print("✗", what)


def local():
    """Temel komutlar, dallar, birleştirme"""
    p = Pair("temel")
    p.g("init"); p.g("status"); p.g("status", "-s"); p.g("log")
    p.sh("printf 'bir\\niki\\nüç\\n' > a.txt; mkdir -p d/e; echo x > d/e/f.txt; echo '*.o' > .gitignore; touch z.o; ln -s a.txt bag; echo '#!/bin/sh' > calis; chmod +x calis; printf 'ad' > 'boş luk.txt'")
    p.g("status"); p.g("status", "-s"); p.g("status", "--ignored", "-s")
    p.g("add", "a.txt", "d"); p.g("status"); p.g("status", "-s", "-b"); p.g("diff", "--cached"); p.g("diff", "--cached", "--stat")
    p.g("add", "."); p.g("status", "--porcelain"); p.g("commit", "-m", "ilk işleme"); p.state()
    p.g("log"); p.g("log", "--oneline"); p.g("show"); p.g("show", "--stat"); p.g("log", "--stat", "--format=%h %an %ae %ad %s"); p.g("log", "--format=fuller")
    p.sh("echo dört >> a.txt; rm d/e/f.txt; echo yeni > yeni; chmod -x calis")
    p.g("status"); p.g("diff"); p.g("diff", "--stat"); p.g("diff", "--name-status"); p.g("commit", "-am", "değişti"); p.state()
    p.g("log", "-p"); p.g("log", "--graph", "--oneline"); p.g("rm", "bag"); p.g("mv", "a.txt", "b.txt"); p.g("status"); p.g("status", "-s"); p.g("diff", "--cached"); p.g("commit", "-m", "taşı"); p.state()
    p.g("show", "HEAD~1:a.txt"); p.g("show", "HEAD^{tree}"); p.g("cat-file", "-p", "HEAD"); p.g("ls-tree", "-r", "HEAD"); p.g("ls-tree", "HEAD"); p.g("ls-files", "-s"); p.g("ls-files", "-o"); p.g("ls-files", "-o", "--exclude-standard")
    p.g("add", "yeni"); p.g("commit", "--amend", "--no-edit"); p.state("amend"); p.g("reflog"); p.g("rev-parse", "HEAD~2", "--short", "HEAD")
    p.g("commit", "-m", "boş"); p.g("commit", "--allow-empty", "-m", "boş"); p.g("add", "olmayan"); p.g("add", "z.o"); p.g("rm", "yok")
    p.g("tag", "v1"); p.g("tag", "-a", "v2", "-m", "ikinci sürüm"); p.g("tag"); p.g("tag", "-n"); p.g("show", "v2"); p.g("describe"); p.g("describe", "--tags"); p.state("etiket")
    # dallar
    p.g("branch", "yan"); p.g("branch"); p.g("branch", "-v"); p.g("switch", "yan", err="strict"); p.sh("echo yan > yan.txt; sed -i 's/iki/İKİ/' b.txt"); p.g("add", "."); p.g("commit", "-m", "yanda"); 
    p.g("checkout", "main", err="strict"); p.g("branch", "-d", "yan"); p.g("diff", "main..yan"); p.g("diff", "main", "yan", "--stat"); p.g("log", "main..yan", "--oneline"); p.g("merge", "yan"); p.state("ff"); p.g("branch", "-d", "yan"); p.g("switch", "-c", "y2", err="strict")
    p.sh("sed -i 's/bir/BİR/' b.txt; echo s >> yan.txt"); p.g("commit", "-am", "y2 değişti"); p.g("switch", "main"); p.sh("echo beş >> b.txt"); p.g("commit", "-am", "main değişti"); p.g("merge", "y2"); p.state("merge"); p.g("log", "--graph"); p.g("log", "--graph", "--oneline", "--all"); p.g("show"); p.g("log", "--merges", "--oneline"); p.g("log", "--first-parent", "--oneline")
    # çakışma
    p.g("switch", "-c", "c1"); p.sh("sed -i 's/İKİ/c1/' b.txt"); p.g("commit", "-am", "c1"); p.g("switch", "main"); p.sh("sed -i 's/İKİ/main/' b.txt"); p.g("commit", "-am", "m1")
    p.g("merge", "c1"); p.state("çakışma"); p.g("status"); p.g("status", "-s"); p.g("diff"); p.g("diff", "--name-only"); p.g("merge", "--abort"); p.state("abort"); p.g("merge", "c1"); p.sh("printf 'BİR\\nçözüm\\n' > b.txt"); p.g("commit", "-m", "x"); p.g("add", "b.txt"); p.g("status"); p.g("commit", "-m", "çöz"); p.g("show"); p.state("çözüldü"); p.g("log", "-1")
    p.g("blame", "b.txt"); p.g("reset", "--hard", "HEAD~1"); p.state("hard"); p.g("reset", "--soft", "HEAD~1"); p.g("status"); p.g("reset"); p.g("restore", "b.txt"); p.state("restore")


def base(n):
    p = Pair(n); p.g("init"); p.sh("seq 1 30 > s.txt; echo merhaba > m.txt; mkdir alt; echo q > alt/q"); p.g("add", "."); p.g("commit", "-m", "ilk"); return p


def history():
    """rebase, cherry-pick, stash, geri alma"""
    p = base("rebase")
    p.g("switch", "-c", "konu"); 
    for i in (3, 10, 20): p.sh(f"sed -i 's/^{i}$/{i} konu/' s.txt"); p.g("commit", "-am", f"konu {i}")
    p.g("switch", "main"); p.sh("sed -i 's/^28$/28 ana/' s.txt; echo z > z"); p.g("add", "."); p.g("commit", "-m", "ana 28"); p.g("switch", "konu")
    p.g("rebase", "main"); p.state("rebase"); p.g("log", "--format=%h %an %ad %cd %s"); p.g("rebase", "main")
    p.g("switch", "main"); p.sh("sed -i 's/^10$/10 ana/' s.txt"); p.g("commit", "-am", "ana 10"); p.g("switch", "konu"); p.g("rebase", "main"); p.g("status"); p.g("diff"); p.g("rebase", "--abort"); p.state("rebase abort")
    p.g("rebase", "main"); p.sh("sed -i '/^<<<<<<<\\|^=======\\|^>>>>>>>/d' s.txt"); p.g("add", "s.txt"); p.g("rebase", "--continue"); p.state("rebase continue"); p.g("log", "-p", "--graph")
    p.g("rebase", "-i", "HEAD~3", GIT_EDITOR="sed -i -e '2s/^pick/squash/' -e '3s/^pick/drop/'"); p.state("rebase -i"); p.g("log", "--format=%B")
    p.g("switch", "-c", "ters", "main"); p.g("cherry-pick", "konu"); p.state("cherry"); p.g("status"); p.g("cherry-pick", "--abort"); p.state("cherry abort"); p.g("revert", "--no-edit", "HEAD"); p.state("revert"); p.g("show"); p.g("revert", "--no-edit", "HEAD"); p.g("log", "-1")
    p.g("cherry-pick", "-x", "konu", "konu~1"); p.state("cherry aralık")
    p = base("stash")
    p.g("stash"); p.sh("echo a >> m.txt; echo b >> s.txt; echo yeni > yeni"); p.g("add", "m.txt"); p.g("stash"); p.state("stash"); p.g("stash", "list"); p.g("stash", "show"); p.g("stash", "show", "-p"); p.g("stash", "pop"); p.state("pop")
    p.g("stash", "push", "-u", "-m", "iletim"); p.state("stash -u"); p.g("stash", "list"); p.g("stash", "apply", "--index"); p.state("apply index"); p.g("stash", "drop"); p.g("stash", "list"); p.g("stash", "-k"); p.state("keep"); p.g("reset", "--hard"); p.g("stash", "pop"); p.state(); p.g("stash", "push", "m.txt"); p.state("yollu"); p.g("stash", "clear"); p.state()
    p = base("geri")
    p.sh("echo a >> m.txt; echo b >> s.txt; rm alt/q; echo y > y"); p.g("add", "m.txt", "y"); p.g("restore", "--staged", "m.txt", err="strict"); p.state(); p.g("checkout", "--", "m.txt", err="strict"); p.state(); p.g("checkout", "alt", err="strict"); p.g("restore", "."); p.state(); p.g("reset", "y"); p.g("clean", "-n"); p.g("clean", "-f"); p.state()
    p.sh("echo 2 >> m.txt"); p.g("commit", "-m", "2", "m.txt"); p.g("commit", "-am", "x"); p.g("checkout", "HEAD~1", "m.txt", err="strict"); p.state(); p.g("restore", "--source", "HEAD~1", "--worktree", "--staged", "."); p.state(); p.g("reset", "--hard"); p.g("checkout", "HEAD~1", err="strict"); p.g("status"); p.g("branch"); p.g("switch", "-", err="strict"); p.g("checkout", "yok"); p.g("switch", "yok"); p.g("switch", "HEAD~1")
    p.sh("echo 3 >> m.txt"); p.g("switch", "-c", "d1"); p.g("status", "-s"); p.g("switch", "main", err="strict"); p.g("commit", "-am", "3"); p.sh("echo 4 >> m.txt"); p.g("switch", "d1"); p.g("checkout", "-f", "d1"); p.state()
    p.sh("mkdir -p x/y; echo 1 > x/y/1; echo 2 > x/2; echo 'x/y' > .git/info/exclude; echo 1 > '#g'"); p.g("status", "-s"); p.g("status", "-s", "-uall"); p.g("add", "-f", "x"); p.g("status", "-s"); p.g("rm", "-r", "--cached", "x"); p.g("clean", "-fd"); p.state(); p.g("clean", "-fdx"); p.state()
    # dosya/dizin yer değiştirmesi, mod, simge bağı
    p = base("tür")
    p.sh("rm m.txt; mkdir m.txt; echo i > m.txt/i; rm -r alt; ln -s s.txt alt; chmod +x s.txt"); p.g("status"); p.g("diff"); p.g("add", "-A"); p.g("diff", "--cached"); p.g("commit", "-m", "tür"); p.g("checkout", "HEAD~1"); p.state(); p.g("switch", "main"); p.state(); p.g("diff", "HEAD~1", "--stat"); p.g("diff", "HEAD~1", "--summary"); p.g("show", "--name-status"); p.g("log", "--oneline", "--", "alt"); p.g("log", "--oneline", "--", "s.txt", "alt/q")
    p.g("config", "x.y", "z t"); p.g("config", "x.y"); p.g("config", "--get", "x.yok"); p.g("config", "alias.st", "status -s"); p.g("st"); p.g("config", "--unset", "x.y"); p.g("-c", "user.name=B", "commit", "--allow-empty", "-m", "b"); p.g("log", "-1", "--format=%an|%cn|%ae|%H|%T|%P|%h|%s|%b|%D|%ar"); p.g("log", "--author=B", "--oneline"); p.g("log", "--grep=tür", "--oneline"); p.g("log", "-n1", "--skip=1", "--oneline"); p.g("log", "--reverse", "--oneline"); p.g("shortlog", "HEAD"); p.g("rev-list", "--count", "HEAD"); p.g("tag", "x"); p.g("log", "--decorate", "--oneline"); p.g("gc"); p.state("gc")


# git http-backend
class H(http.server.BaseHTTPRequestHandler):
    def log_message(s, *a): pass
    def do(s):
        u = urllib.parse.urlsplit(s.path); n = int(s.headers.get("Content-Length") or 0)
        e = {"GIT_PROJECT_ROOT": BASE, "GIT_HTTP_EXPORT_ALL": "1", "PATH_INFO": u.path, "QUERY_STRING": u.query, "REQUEST_METHOD": s.command, "CONTENT_TYPE": s.headers.get("Content-Type", ""), "CONTENT_LENGTH": str(n), "PATH": os.environ["PATH"], "REMOTE_USER": "x", "REMOTE_ADDR": "x", "HOME": BASE}
        if s.headers.get("Git-Protocol"): e["GIT_PROTOCOL"] = s.headers["Git-Protocol"]
        o = subprocess.run(["git", "http-backend"], env=e, input=s.rfile.read(n), capture_output=True).stdout
        h, b = o.split(b"\r\n\r\n", 1); st = 200; hs = []
        for l in h.decode().split("\r\n"):
            k, v = l.split(": ", 1)
            if k == "Status": st = int(v.split()[0])
            else: hs.append((k, v))
        s.send_response(st); [s.send_header(*x) for x in hs]; s.end_headers(); s.wfile.write(b)
    do_GET = do_POST = do


def remotes():
    """Uzak depolar: dizin, http, ssh"""
    srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H); threading.Thread(target=srv.serve_forever, daemon=True).start()
    port = srv.server_address[1]
    for kind in ("yerel", "http", "ssh"):
        p = Pair("uzak-" + kind); p.g("init", "--bare", "../u.git"); p.sh("git -C ../u.git config http.receivepack true")
        url = {"yerel": lambda w: f"{w}/u.git", "http": lambda w: f"http://127.0.0.1:{port}{w[len(BASE):]}/u.git", "ssh": lambda w: f"ssh://x@yerel{w}/u.git"}[kind]
        open(f"{BASE}/ssh.sh", "w").write('#!/bin/sh\nwhile [ "$1" != "x@yerel" ]; do shift; done; shift\nexec sh -c "$*"\n'); os.chmod(f"{BASE}/ssh.sh", 0o755)
        kw = {"GIT_SSH": f"{BASE}/ssh.sh", "GIT_SSH_VARIANT": "simple"}
        def g(*a, **k):
            return p.g(*a, **{**kw, **k})
        for d in p.d: open(d + "/ev/.gitconfig", "a").write(f"[url \"{url(d)}\"]\n\tinsteadOf = U:\n")
        p.sh("seq 1 200 > a; echo b > b"); g("init", "."); g("add", "."); g("commit", "-m", "ilk")
        for w, d in zip(("git", G), p.d): subprocess.run([w, "remote", "add", "origin", url(d)], cwd=d + "/is", env=p.env(d), check=True)
        g("push"); g("push", "-u", "origin", "main", err="strict" if kind == "yerel" else True); p.state("push"); g("status"); g("push")
        p.sh("echo c > c"); g("add", "c"); g("commit", "-m", "c"); g("status"); g("branch", "-vv"); g("push", err="strict"); g("tag", "-a", "v1", "-m", "v1"); g("push", "--tags"); g("ls-remote"); g("ls-remote", "origin", "main")
        for w, d in zip(("git", G), p.d):
            r = subprocess.run([w, "clone", url(d), "../k2"], cwd=d + "/is", env=p.env(d, **kw), capture_output=True); count(r.returncode == 0, f"{kind}: {w} clone")
        p.cwd = "k2"; p.state("clone"); g("log", "--format=%H %s"); g("branch", "-a"); p.sh("seq 201 210 >> a"); g("commit", "-am", "k2"); g("push"); p.state("k2 push")
        p.cwd = "is"; g("fetch", err="strict"); g("status"); g("pull"); p.state("pull"); p.sh("echo is > is"); g("add", "."); g("commit", "-m", "is"); 
        p.cwd = "k2"; p.sh("echo k3 > k3"); g("add", "."); g("commit", "-m", "k3"); g("push"); p.cwd = "is"; g("push"); g("pull"); g("pull", "--no-rebase", same=False); g("log", "--graph", "--format=%s%d %an", same=False); g("reset", "--hard", "HEAD~1", same=False); g("pull", "--rebase"); p.state("pull rebase"); g("push")
        g("switch", "-c", "dal"); g("push", "-u", "origin", "HEAD"); p.cwd = "k2"; g("pull"); g("switch", "dal"); p.state("dwim"); g("switch", "main"); g("push", "origin", "--delete", "dal"); p.cwd = "is"; g("fetch", "-p", err="strict"); p.state("prune"); g("branch", "-vv")
        g("commit", "--amend", "-m", "değişti"); g("push"); g("push", "origin", "HEAD:main"); g("push", "-f", "origin", "HEAD:main"); p.state("zorla")
        for w, d in zip(("git", G), p.d):
            u = ("file://" if kind == "yerel" else "") + url(d)
            r = subprocess.run([w, "clone", "--depth", "2", u, "../sig"], cwd=d + "/is", env=p.env(d, **kw), capture_output=True); count(r.returncode == 0, f"{kind}: {w} clone")
        p.cwd = "sig"; g("log", "--format=%h %s%d"); g("fetch", "--unshallow"); p.state("tam"); g("log", "--oneline")
        g("remote"); g("remote", "rename", "origin", "yeni"); p.state("rename"); g("branch", "-vv"); g("remote", "remove", "yeni"); p.state("remove")


def server():
    """Gerçek git istemcisi, Larp'ın upload-pack ve receive-pack'i"""
    p = Pair("sunucu"); d = f"{BASE}/sunucu"
    up, down = f"{G} receive-pack", f"{G} upload-pack"
    def sh(cmd):
        r = subprocess.run(["bash", "-ec", cmd], cwd=d, env=p.env(p.d[0]), capture_output=True, text=True)
        count(r.returncode == 0, f"{cmd}\n{r.stdout}{r.stderr}")
        return r.stdout
    sh("git init -q w; cd w; for i in $(seq 1 60); do seq $i $((i*7)) > f$((i%9)); git add .; git commit -qm $i; done; git tag -a v1 -m v1; git init -q --bare ../u.git")
    sh(f"cd w; git push -q --receive-pack='{up}' ../u.git main v1; seq 5 > yeni; git add .; git commit -qm yeni; git push -q --receive-pack='{up}' ../u.git main HEAD:refs/heads/dal :v1")
    r = sh("cd u.git; git fsck --strict --full --no-dangling; git for-each-ref --format='%(refname)'; git rev-list --count dal")
    count(r.split() == ["refs/heads/dal", "refs/heads/main", "61"], f"sunucuya gönderilen: {r}")
    r = sh(f"git clone -q -u '{down}' \"file://$PWD/u.git\" k; cd k; git fsck --strict; git rev-list --count HEAD; git diff --stat origin/dal")
    count(r.split() == ["61"], f"sunucudan kopyalanan: {r}")
    r = sh(f"git clone -q --depth 3 -u '{down}' \"file://$PWD/u.git\" s; cd s; git rev-list --count HEAD; git fetch -q --unshallow --upload-pack='{down}'; git rev-list --count HEAD; git fsck")
    count(r.split() == ["3", "61"], f"sığ kopya: {r}")
    # Geçmişi silen gönderim zorlanmadan kabul edilmez
    r = subprocess.run(["git", "push", "-q", f"--receive-pack={up}", "../u.git", "HEAD~5:main"], cwd=f"{d}/w", env=p.env(p.d[0]), capture_output=True)
    count(r.returncode != 0, "geri sarma kabul edildi")


# ───────────────────────────── Rastgele birleştirmeler ─────────────────────────────

WORDS = ["a", "b", "c", "}", "{", "", "x = 1", "return", "foo()", "bar()"]
NAMES = ["f1", "f2", "d/f3", "d/f4", "f1/x", "e"]
ENV = {"HOME": BASE, "PATH": os.environ["PATH"], "GIT_CONFIG_NOSYSTEM": "1", "LC_ALL": "C.UTF-8", "GIT_AUTHOR_DATE": "1700000000 +0300", "GIT_COMMITTER_DATE": "1700000000 +0300",
       **{f"GIT_{w}_{k}": "a@b" for w in ("AUTHOR", "COMMITTER") for k in ("NAME", "EMAIL")}}


def run(tool, d, *a):
    p = subprocess.run([tool, *a], cwd=d, env=ENV, capture_output=True)
    return p.returncode, p.stdout.decode(errors="replace"), p.stderr.decode(errors="replace")


def edit(r, l):
    l = l[:]
    for _ in range(r.randint(1, 4)):
        i = r.randint(0, len(l))
        match r.choice("eeessss" + "ddd"):
            case "e": l[i:i] = [r.choice(WORDS) for _ in range(r.randint(1, 4))]
            case "s": del l[i:i + r.randint(1, 4)]
            case _: l[i:i + r.randint(1, 3)] = [r.choice(WORDS) + str(r.randint(0, 3)) for _ in range(r.randint(1, 3))]
    return l


def put(d, t):
    for n in os.listdir(d):
        if n != ".git":
            p = f"{d}/{n}"
            shutil.rmtree(p) if os.path.isdir(p) else os.unlink(p)
    for f, (l, end) in t.items():
        os.makedirs(os.path.dirname(f"{d}/{f}"), exist_ok=True)
        with open(f"{d}/{f}", "w") as o: o.write("\n".join(l) + "\n" * end)


def mutate(r, t):
    """Dosyaları değiştirir, siler, adlarını değiştirir, ekler."""
    t = dict(t)
    free = lambda g, f=None: g not in t and not any(x.startswith(g + "/") or g.startswith(x + "/") for x in t if x != f)
    for f in list(t):
        k = r.random()
        if k < .55: t[f] = (edit(r, t[f][0]), t[f][1] ^ (r.random() > .9))
        elif k < .62: del t[f]
        elif k < .74 and free(g := r.choice(NAMES), f): t[g] = t.pop(f)
    if r.random() < .25 and free(g := r.choice(NAMES)): t[g] = ([r.choice(WORDS) for _ in range(r.randint(1, 8))], True)
    return t


def files(d):
    return {os.path.relpath(f"{r}/{n}", d): open(f"{r}/{n}").read() for r, _, l in os.walk(d) if "/.git" not in r for n in l}


def fuzz(n, seed):
    different = conflicts = 0
    for s in range(seed, seed + n):
        r = random.Random(s); g, l = f"{BASE}/g", f"{BASE}/l"; os.mkdir(g)
        git = lambda *a: run("git", g, *a)
        save = lambda m: (git("add", "-A"), git("commit", "--allow-empty", "-qm", m))
        git("init", "-qb", "main")
        t = {f: ([r.choice(WORDS) + (str(i) if r.random() < .6 else "") for i in range(r.randint(3, 25))], True) for f in NAMES[:r.randint(1, 4)]}
        put(g, t); save("0"); a, b = mutate(r, t), mutate(r, t)
        git("checkout", "-qb", "o"); put(g, b); save("b"); git("checkout", "-q", "main"); put(g, a); save("a")
        if r.random() < .35:  # çapraz birleştirme: iki ortak ata
            git("tag", "A"); git("tag", "B", "o"); git("merge", "-qm", "x1", "B"); save("x1")
            git("checkout", "-q", "o"); git("merge", "-qm", "x2", "A"); save("x2"); git("checkout", "-q", "main")
        shutil.copytree(g, l, symlinks=True)
        op = ["-c", "merge.conflictstyle=" + r.choice(["merge", "diff3", "zdiff3"]), *r.choice([["merge", "-m", "m", "o"]] * 2 + [["rebase", "o"], ["cherry-pick", "o"]])]
        x, y = git(*op), run(G, l, *op)
        see = lambda d, c: (c != 0, run("git", d, "ls-files", "-s"), run("git", d, "rev-parse", "HEAD^{tree}"), files(d))
        conflicts += x[0] != 0
        count("panicked" not in y[2], f"tohum {s}: çıkış kodu {y[0]}\n{y[2]}")
        # Taşınan dizine eklenen dosya önerisi yok
        if "file location" not in x[1] and see(g, x[0]) != see(l, y[0]):
            different += 1
            if TEXT: print(f"≠ tohum {s} {op[1:]}\n--- git\n{x[1]}\n--- larp\n{y[1]}")
        shutil.rmtree(g); shutil.rmtree(l)
    print(f"rastgele: {n} birleştirme, {conflicts} çakışmalı, {different} farklı")
    # Dosyayla dizinin yer değiştirdiği nadir durumlarda farklı olabilir
    count(different <= n // 50, "çok fazla farklı birleştirme")


try:
    if "--rastgele" in sys.argv:
        o = [int(a) for a in sys.argv[sys.argv.index("--rastgele") + 1:] if a.isdigit()]
        fuzz(o[0] if o else 1000, o[1] if len(o) > 1 else random.randrange(1 << 30))
    else:
        local(); history(); remotes(); server(); fuzz(150, 1)
finally:
    shutil.rmtree(BASE, ignore_errors=True)
print(f"git: {tot - bad}/{tot} aynı")
sys.exit(bad > 0)
