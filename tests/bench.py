"""Synthetic Linux benchmark, including process startup."""
import os, pathlib, resource, subprocess, sys, tempfile, time

binary = pathlib.Path(sys.argv[1]).resolve()
with tempfile.TemporaryDirectory() as folder:
    root = pathlib.Path(folder) / "repo"
    root.mkdir()
    os.environ["TUCK_HOME"] = str(root.parent / "cache")
    for i in range(10000):
        (root / f"service{i}.ts").write_text(f"export class Service{i} {{ run() {{ return {i}; }} }}")
    for cmd in [["index"], ["status"], ["context", "Service9999"], ["index"]]:
        t = time.perf_counter()
        result = subprocess.check_output([binary, "--root", root, *cmd],text=True)
        print(cmd, round(time.perf_counter()-t, 4), result.strip())
        if cmd[0] == "context":
            (root / "service5.ts").write_text("class Edited {}")
    print("Peak child RSS (KiB)", resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss)
