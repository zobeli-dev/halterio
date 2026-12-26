#!/usr/bin/env python3
"""Top functions in a samply profile, by inclusive and self CPU time.

Record with `samply record --save-only --unstable-presymbolicate -o P.json -- BIN`
(a `cargo build --profile profiling` binary carries the symbols), then:

    samply-top.py P.json [--thread main] [--from MS] [--to MS] [--top 40]
                  [--match SUBSTR] [--callers SUBSTR]

--from/--to are wall-clock epoch milliseconds (as printed by
HALTERIO_STARTUP_TRACE or scripts/perf-bench.mjs) or offsets from the profile
start when below 1e12. --match limits the inclusive list to frames containing
SUBSTR; --callers prints who calls frames containing SUBSTR; --under keeps
only samples below a frame containing SUBSTR.
"""
import argparse
import bisect
import collections
import json
import pathlib


def load(path):
    profile = json.loads(pathlib.Path(path).read_text())
    syms_path = pathlib.Path(str(path).removesuffix(".json") + ".syms.json")
    syms = json.loads(syms_path.read_text()) if syms_path.exists() else {"data": [], "string_table": []}
    table = {}
    for lib in syms["data"]:
        entries = sorted(lib["symbol_table"], key=lambda e: e["rva"])
        table[lib["debug_name"]] = ([e["rva"] for e in entries], entries)
    return profile, table, syms["string_table"]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("profile")
    parser.add_argument("--thread", default="main")
    parser.add_argument("--from", dest="start", type=float)
    parser.add_argument("--to", dest="end", type=float)
    parser.add_argument("--top", type=int, default=40)
    parser.add_argument("--match")
    parser.add_argument("--callers")
    parser.add_argument("--under", help="only samples with a frame containing this")
    args = parser.parse_args()
    profile, table, strings = load(args.profile)
    origin = profile["meta"]["startTime"]
    libs = profile["libs"]

    def window(value):
        if value is None:
            return None
        return value - origin if value > 1e12 else value

    start, end = window(args.start), window(args.end)
    threads = [t for t in profile["threads"]
               if (args.thread == "main" and t.get("isMainThread")) or t["name"] == args.thread]
    if not threads:
        raise SystemExit(f"no thread {args.thread!r}: " + ", ".join(sorted({t['name'] for t in profile['threads']})))
    total_weight = 0
    inclusive = collections.Counter()
    exclusive = collections.Counter()
    callers = collections.Counter()
    for thread in threads:
        frames, stacks, funcs = thread["frameTable"], thread["stackTable"], thread["funcTable"]
        resources = thread["resourceTable"]
        names = {}

        def name(frame):
            if frame in names:
                return names[frame]
            func = frames["func"][frame]
            resource = funcs["resource"][func]
            lib = libs[resources["lib"][resource]] if resource is not None and resource >= 0 else None
            label = thread["stringArray"][funcs["name"][func]]
            if lib and lib["debugName"] in table:
                rvas, entries = table[lib["debugName"]]
                index = bisect.bisect_right(rvas, frames["address"][frame]) - 1
                if index >= 0 and frames["address"][frame] < rvas[index] + entries[index]["size"]:
                    label = strings[entries[index]["symbol"]]
            names[frame] = label
            return label

        samples = thread["samples"]
        weights = samples.get("threadCPUDelta") or samples.get("weight") or [1] * samples["length"]
        for stack, time, weight in zip(samples["stack"], samples["time"], weights):
            if stack is None or (start is not None and time < start) or (end is not None and time > end):
                continue
            weight = weight or 0
            total_weight += weight
            seen = set()
            chain = []
            node = stack
            while node is not None:
                chain.append(name(stacks["frame"][node]))
                node = stacks["prefix"][node]
            if args.under and not any(args.under in label for label in chain):
                total_weight -= weight
                continue
            exclusive[chain[0]] += weight
            for index, label in enumerate(chain):
                if label not in seen:
                    seen.add(label)
                    inclusive[label] += weight
                if args.callers and args.callers in label and index + 1 < len(chain):
                    callers[chain[index + 1]] += weight
    unit = "µs CPU" if threads[0]["samples"].get("threadCPUDelta") else "samples"
    print(f"thread={args.thread} total={total_weight / 1000:.1f} ms ({unit})")

    def show(title, counter):
        print(f"\n== {title}")
        for label, weight in counter.most_common(args.top):
            print(f"{100 * weight / max(total_weight, 1):6.1f}% {weight / 1000:9.1f} ms  {label[:160]}")

    selected = collections.Counter({k: v for k, v in inclusive.items() if not args.match or args.match in k})
    show("inclusive", selected)
    show("self", exclusive)
    if args.callers:
        show(f"callers of *{args.callers}*", callers)


if __name__ == "__main__":
    main()
