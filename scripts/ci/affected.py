#!/usr/bin/env python3
"""Can a pull request's changes reach a test job?

usage: git diff --no-renames --name-only <base> <head> | affected.py <package>...

The packages are the ones the job tests. Prints `run=true` or `run=false` (and
appends it to $GITHUB_OUTPUT when set), with the reason on stderr.

`run=false` only when every changed file is one of:
  * inside a workspace crate that none of the packages depend on, counting
    normal, dev and build dependencies of every target;
  * inside a vendored workspace (`exclude` in the root manifest) that none of the
    packages depend on;
  * outside every crate and documentation (`docs/**`, `*.md`).
Anything else runs the job: the root manifests, the lockfile, CI files, `dist/`
(crates include files from it), a file this script can't place. So does any
error here. The crate graph is read from the manifests on each run, so a new
dependency edge is picked up without touching this script.

It assumes a crate reads no file from inside another crate it doesn't depend
on. That holds today (the engine's tests read fixtures from `crates/harness`,
which the engine depends on).
"""
import glob
import os
import sys
import tomllib

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))


def load(path):
    with open(path, "rb") as f:
        return tomllib.load(f)


def dependency_tables(manifest):
    kinds = ("dependencies", "dev-dependencies", "build-dependencies")
    for kind in kinds:
        yield manifest.get(kind, {})
    for target in manifest.get("target", {}).values():
        for kind in kinds:
            yield target.get(kind, {})


def workspace():
    """(crate dir -> package name, package name -> names of the workspace crates it depends on)."""
    root = load(os.path.join(ROOT, "Cargo.toml"))
    shared = root["workspace"].get("dependencies", {})
    dirs = {}
    manifests = {}
    for pattern in root["workspace"]["members"]:
        for path in sorted(glob.glob(os.path.join(ROOT, pattern))):
            manifest_path = os.path.join(path, "Cargo.toml")
            if not os.path.isfile(manifest_path):
                continue
            manifest = load(manifest_path)
            rel = os.path.relpath(path, ROOT).replace(os.sep, "/")
            dirs[rel] = manifest["package"]["name"]
            manifests[rel] = manifest
    # A vendored workspace counts as one package: a change anywhere in it reaches
    # every crate that depends on any of its crates.
    vendored = [path.rstrip("/") for path in root["workspace"].get("exclude", [])]
    edges = {rel: set() for rel in vendored}
    for rel, manifest in manifests.items():
        deps = set()
        for table in dependency_tables(manifest):
            for name, spec in table.items():
                if not isinstance(spec, dict):
                    continue
                base = rel
                if spec.get("workspace"):
                    spec = shared.get(name, {})
                    base = "."
                if isinstance(spec, dict) and "path" in spec:
                    target = os.path.normpath(os.path.join(base, spec["path"])).replace(os.sep, "/")
                    inside = next((v for v in vendored if target.startswith(v + "/")), None)
                    if inside:
                        deps.add(inside)
                        continue
                    if target not in dirs:
                        raise ValueError(f"{rel}: path dependency {name} is not a workspace member")
                    deps.add(dirs[target])
        edges[dirs[rel]] = deps
    dirs.update({rel: rel for rel in vendored})
    return dirs, edges


def closure(seeds, edges):
    seen = set()
    stack = list(seeds)
    while stack:
        name = stack.pop()
        if name in seen:
            continue
        if name not in edges:
            raise ValueError(f"{name} is not a workspace package")
        seen.add(name)
        stack.extend(edges[name])
    return seen


def owner(path, dirs):
    best = None
    for rel in dirs:
        if path.startswith(rel + "/") and (best is None or len(rel) > len(best)):
            best = rel
    return dirs[best] if best else None


def decide(packages, changed):
    if not packages:
        return True, "no packages given"
    if not changed:
        return True, "no changed files to judge by"
    dirs, edges = workspace()
    needed = closure(packages, edges)
    untouched = set()
    for path in changed:
        crate = owner(path, dirs)
        if crate is None:
            if path.startswith("docs/") or path.endswith(".md"):
                continue
            return True, f"{path} is outside the crates"
        if crate in needed:
            return True, f"{path} is in {crate}, which these suites build"
        untouched.add(crate)
    return False, "only documentation and crates these suites don't build changed: " + (
        ", ".join(sorted(untouched)) or "none"
    )


def main():
    changed = [line.strip() for line in sys.stdin if line.strip()]
    try:
        run, reason = decide(sys.argv[1:], changed)
    except Exception as error:  # fail open: a wrong skip hides a failing test
        run, reason = True, f"could not read the workspace ({error})"
    line = f"run={'true' if run else 'false'}"
    print(line)
    print(reason, file=sys.stderr)
    output = os.environ.get("GITHUB_OUTPUT")
    if output:
        with open(output, "a") as f:
            f.write(line + "\n")
            f.write(f"reason={reason}\n")


if __name__ == "__main__":
    main()
