#!/usr/bin/env python3
"""Habla con `efiles --native-host` como lo haría un navegador (mensajería nativa)."""
import json, struct, subprocess, sys

def talk(binary, msgs):
    p = subprocess.Popen([binary, "--native-host", "chrome-extension://x/"], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    out = []
    for m in msgs:
        b = json.dumps(m).encode()
        p.stdin.write(struct.pack("<I", len(b)) + b)
        p.stdin.flush()
        n = struct.unpack("<I", p.stdout.read(4))[0]
        out.append(json.loads(p.stdout.read(n)))
    p.stdin.close()
    p.wait(timeout=10)
    return out

if __name__ == "__main__":
    print(json.dumps(talk(sys.argv[1], [json.loads(a) for a in sys.argv[2:]])))
