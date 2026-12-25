import os, subprocess


def once(steps, multi=False):
    env = dict(os.environ, UNDO_STEPS=steps)
    if multi:
        env["UNDO_MULTILINE"] = "1"
    r = subprocess.run([os.path.abspath("stress.exe"), "--exact", "text_input::tests::undo_probe", "--nocapture"],
                       env=env, capture_output=True, timeout=60)
    return r.stdout.decode("utf-8", "replace") + r.stderr.decode("utf-8", "replace")

def rate(steps, n=8):
    outs = [once(steps) for _ in range(n)]
    d = sum("RESULT DROPPED" in o for o in outs)
    k = sum("RESULT kept" in o for o in outs)
    last = [l for l in outs[-1].splitlines() if l.startswith("RESULT")] or outs[-1].splitlines()[-12:]
    print(f"{d} dropped {k} kept | {steps} | {last}", flush=True)

CJK = "ins:你好世界"
print("## sections")
print("# texts")
for t in ["你好世界", "你", "y", "yyyy", "y你", "é", "😀", "Привет", "かな", "한글", "…", "“”"]:
    rate(f"key:08 sleep:40 ins:{t}")
print("# keys and characters before it")
for k in ["down:08", "down:08 up:08", "key:25", "key:2E", "sel:1 key:2E", "type:x", "down:58 wmchar:x", "down:58 wmchar:x up:58",
          "down:58 type:x", "down:11 up:11", "down:10 up:10", "up:08", "sel:1"]:
    rate(f"{k} sleep:40 {CJK}")
print("# delays")
for d in [0, 5, 10, 15, 20, 30, 100, 1000, 3000]:
    rate(f"key:08 sleep:{d} {CJK}")
print("# app paths")
for p in ["type:你好", "type:x sleep:40 type:你好", "down:58 type:x sleep:40 type:你好", f"insp:你好 sleep:40 {CJK}",
          f"type:x sleep:40 insp:你好 sleep:40 {CJK}", f"type:x stop sleep:40 undo sleep:40 {CJK}"]:
    rate(f"key:08 sleep:40 {p}")
print("# possible fixes")
for f in [f"stop {CJK}", f"up:08 {CJK}", f"down:11 up:11 {CJK}", f"noctf {CJK}", f"nospell {CJK}", f"noautofont {CJK}",
          f"sel:2 {CJK}", f"sel:0 sel:2 {CJK}", "settextex:你好世界", "tomset:你好世界", "tomtype:你好世界", "tomwrap:你好世界",
          "wmchar:你好世界", f"ins: {CJK}", f"up:08 sleep:1 {CJK}"]:
    rate(f"key:08 sleep:40 {f}")
for f in ["noctf", "nospell", "noautofont"]:
    rate(f"{f} key:08 sleep:40 {CJK}")
for s in [f"key:08 sleep:40 {CJK}", "key:08 sleep:40 settextex:你好世界", "key:08 sleep:40 tomset:你好世界", "key:08 sleep:40 tomtype:你好世界"]:
    print("---", s)
    print("\n".join(l for l in once(s).splitlines() if l.startswith(("STEP", "RESULT"))), flush=True)
