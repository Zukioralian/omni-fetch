# Benchmarking

[Русский](../ru/benchmarking.md) | [README](../../README.md)

Once the cache is warm, collector work is short and process startup eats the rest. Measure spawn to exit of the whole binary. `--timing` starts its clock after bring-up and puts `Instant::now()` around every module. `hyperfine` still prints a mean that outliers drag around. The tool this repo treats as the reference is the C harness in `bench/harness.c`.

## Build the harness

A C compiler is enough:

```sh
clang -O2 -Wall -Wextra -o bench/harness bench/harness.c
```

`gcc` works the same way. The compiled `bench/harness` file stays local. Don't commit it.

## Compare stdout

`--check` runs each command once, captures stdout, and fails if the byte streams differ. Do that before you time two builds:

```sh
bench/harness --check -- \
    ./target/x86_64-unknown-linux-musl/release/omni-fetch --logo none -- \
    /path/to/other/omni-fetch --logo none
```

Separate commands with `--`. The harness does not start a shell.

## Time a binary

```sh
bench/harness --warmup 50 --runs 200 -- \
    ./target/x86_64-unknown-linux-musl/release/omni-fetch --logo none
```

Several commands in one invocation:

```sh
bench/harness --warmup 50 --runs 200 -- \
    ./target/x86_64-unknown-linux-musl/release/omni-fetch --logo none -- \
    ./target/x86_64-unknown-linux-musl/release/omni-fetch --logo none --no-cache
```

Defaults are `--warmup 40`, `--runs 150`, and `--cpu 0`. `--cpu N` pins the harness to that CPU on Linux. Pass `--cpu -1` to leave affinity alone. Darwin and Windows have no `sched_setaffinity` in this harness, so the flag is ignored there. The harness itself is POSIX; time a Windows build with `--timing` or another stopwatch.

For each command the harness prints wall time (`CLOCK_MONOTONIC_RAW` from `posix_spawn` to `wait4`) and cpu time (child user plus system from `rusage`). Each line shows min, median, and p90. Trust the median. The min is the quietest sample; p90 shows how noisy the machine was.

stdout and stderr of the measured binary go to `/dev/null`, so a terminal does not inflate the run.

## What the numbers include

Wall time covers process creation, the dynamic loader when the binary needs one, the collector work, and exit. A static musl `omni-fetch` and a 16 KiB static fetcher therefore sit closer to a statically linked empty program than to `/bin/true`, which is a dynamically linked glibc binary.

`--timing` is still useful when you want the expensive module inside one process. It is the wrong tool for comparing two full binaries.

Times move with the CPU, the disk, the loaded modules, and cache state. A local median is not a promise for other machines. Use `--all --no-cache` for the broad cold path, or `-m` to isolate one collector.

## `--timing`

```sh
./target/release/omni-fetch --timing --logo none
```

Per-module and stage times go to stderr after the table. Find a slow collector that way, then confirm the full process change with the harness.
