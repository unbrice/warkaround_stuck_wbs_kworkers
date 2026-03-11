use criterion::{criterion_group, criterion_main, Criterion};
use procfs::process::all_processes;
use procfs::WithCurrentSystemInfo;
use chrono::{DateTime, Local};
use glob_match::glob_match;

pub fn criterion_benchmark(c: &mut Criterion) {
    let mut group = c.benchmark_group("proc_scan_optimization");

    let process_glob = "kworker/*inode_switch_wbs*";

    group.bench_function("baseline", |b| b.iter(|| {
        let is_kworker = |p: &(u32, String, DateTime<Local>)| p.0 == 0 && glob_match(process_glob, &p.1);

        let processes = all_processes().unwrap();
        let _ = processes
            .filter_map(Result::ok)
            .filter_map(|p| {
                let stat = p.stat().ok()?;
                let uid = p.uid().ok()?;
                let starttime: DateTime<Local> = stat.starttime().get().ok()?;
                Some((uid, stat.comm, starttime))
            })
            .filter(is_kworker)
            .min_by_key(|(_, _, starttime)| *starttime);
    }));

    group.bench_function("optimized", |b| b.iter(|| {
        let is_kworker_comm = |comm: &str| glob_match(process_glob, comm);
        let is_kworker_info = |uid: u32| uid == 0;

        let processes = all_processes().unwrap();
        let _ = processes
            .filter_map(Result::ok)
            .filter_map(|p| {
                let stat = p.stat().ok()?;

                // Fast path filter using just comm from stat
                if !is_kworker_comm(&stat.comm) {
                    return None;
                }

                // Deeper checks only if comm matched
                let uid = p.uid().ok()?;
                if !is_kworker_info(uid) {
                    return None;
                }

                let starttime: DateTime<Local> = stat.starttime().get().ok()?;
                Some((uid, stat.comm, starttime))
            })
            .min_by_key(|(_, _, starttime)| *starttime);
    }));

    group.finish();
}

criterion_group!(benches, criterion_benchmark);
criterion_main!(benches);
