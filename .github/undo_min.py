import os, subprocess
from functools import lru_cache

def once(steps, multi=False):
    env = dict(os.environ, UNDO_STEPS=steps)
    if multi:
        env["UNDO_MULTILINE"] = "1"
    r = subprocess.run([os.path.abspath("stress.exe"), "--exact", "text_input::tests::undo_probe", "--nocapture"],
                       env=env, capture_output=True, timeout=60)
    return r.stdout.decode("utf-8", "replace") + r.stderr.decode("utf-8", "replace")

@lru_cache(None)
def drops(steps):
    return all("RESULT DROPPED" in once(steps) for _ in range(3))

def rate(steps, n=10, multi=False):
    outs = [once(steps, multi) for _ in range(n)]
    d = sum("RESULT DROPPED" in o for o in outs)
    k = sum("RESULT kept" in o for o in outs)
    return f"{d} dropped, {k} kept of {n}"

def minimize(steps):
    head, tail = steps[:-1], steps[-1]
    size = max(1, len(head) // 2)
    while True:
        i, changed = 0, False
        while i < len(head):
            shorter = head[:i] + head[i + size:]
            if drops(shorter + tail):
                head, changed = shorter, True
            else:
                i += size
        if size > 1:
            size //= 2
        elif not changed:
            return head + tail

S1 = "VAxNTpsIEpZZYY"
S2 = "VAwlNTpsIEpZZ"
ZR = "VeBzNTpsCEpYRpZ"
print("## sections", flush=True)
for name, s in {
    "full": S1 + S2 + ZR + "VAxPI", "full no pause": S1 + S2 + ZR + "VAxI", "last only": "VAxPI",
    "zero+last": ZR + "VAxPI", "s1+last": S1 + "VAxPI", "s2+last": S2 + "VAxPI",
    "s1+s2+last": S1 + S2 + "VAxPI", "s1+zero+last": S1 + ZR + "VAxPI", "s2+zero+last": S2 + ZR + "VAxPI",
    "full, long pause": S1 + S2 + ZR + "VAxQI", "full, twice": S1 + S2 + ZR + "VAxPIpVAxPI",
    "full, one letter": S1 + S2 + ZR + "VAxPi", "full, insertText": S1 + S2 + ZR + "VAxPj",
    "full, no new value": S1 + S2 + ZR + "AxPi",
}.items():
    print(f"{name}: single {rate(s)}; multi {rate(s, multi=True)}   [{s}]", flush=True)
print("## minimized", flush=True)
seen = set()
for tail in ["VAxPI", "VAxPi", "VAxPj", "AxPi", "PzPi"]:
    full = S1 + S2 + ZR + tail
    if not drops(full):
        print(f"{full}: does not always drop", flush=True)
        continue
    m = minimize(full)
    print(f"{full} -> {m}: {rate(m, 20)}; without pauses {rate(m.replace('P', ''), 20)}", flush=True)
    if m not in seen:
        seen.add(m)
        print("\n".join(l for l in once(m).splitlines() if l.startswith(("STEP", "RESULT"))), flush=True)
