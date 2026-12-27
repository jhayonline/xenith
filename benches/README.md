# Compiler benchmarks

These standalone source files are small native compiler workloads. To run one,
copy it into a project entry point:

```sh
xenith new loop_bench
cp benches/counting_loop.xen loop_bench/src/main.xen
cd loop_bench
xenith check
xenith build
time target/host/debug/loop_bench
```

In place of `counting_loop.xen`, use `fib.xen` to measure recursive calls,
`floats.xen` for floating-point arithmetic, `bodies.xen` for structs in a list, or
`words.xen` for a map that grows. Build first and time the executable separately so compilation time is
not included in the program measurement.
