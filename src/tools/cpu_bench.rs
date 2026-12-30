use aes::Aes128;
use aes::cipher::{BlockEncrypt, KeyInit, generic_array::GenericArray};
use des::Des;
use md5::Md5;
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha384, Sha512};
use sm3::Sm3;
use sm4::Sm4;
use std::{
    hint::black_box,
    sync::{
        Arc, Barrier, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

pub const NAMES: [&str; 10] = [
    "质数搜索",
    "MD5",
    "SHA1",
    "SHA256",
    "SHA384",
    "SHA512",
    "SM3",
    "SM4",
    "AES-128",
    "DES",
];
const WINDOW: Duration = Duration::from_millis(300);

pub struct Score {
    pub name: &'static str,
    pub rate: f64,
    pub unit: &'static str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Single,
    Multi,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Single => "单线程",
            Self::Multi => "多线程",
        }
    }
}

pub struct Report {
    pub mode: Mode,
    pub workers: usize,
    pub scores: Vec<Score>,
}

fn primes(limit: u64) -> u64 {
    let mut count = 0;
    for n in 2..limit {
        let mut divisor = 2;
        while divisor <= n / divisor {
            if n % divisor == 0 {
                break;
            }
            divisor += 1;
        }
        if divisor > n / divisor {
            count += 1;
        }
    }
    count
}

fn measure(
    mut operation: impl FnMut() -> usize,
    stop: &AtomicBool,
    deadline: Instant,
) -> Result<usize, String> {
    let mut work = 0usize;
    while Instant::now() < deadline {
        if stop.load(Ordering::Relaxed) {
            return Err("CPU 跑分已取消".into());
        }
        work += operation();
    }
    Ok(work)
}

fn hash<D: Digest + Default>(stop: &AtomicBool, deadline: Instant) -> Result<usize, String> {
    let data = [0x5au8; 65536];
    measure(
        || {
            black_box(D::digest(black_box(&data)));
            data.len()
        },
        stop,
        deadline,
    )
}

fn encrypt<C: BlockEncrypt + KeyInit>(
    stop: &AtomicBool,
    deadline: Instant,
) -> Result<usize, String> {
    let cipher = C::new(&Default::default());
    let mut block = GenericArray::<u8, C::BlockSize>::default();
    measure(
        || {
            for _ in 0..1024 {
                cipher.encrypt_block(&mut block);
            }
            black_box(&block);
            1024 * block.len()
        },
        stop,
        deadline,
    )
}

fn workload(index: usize, stop: &AtomicBool, deadline: Instant) -> Result<usize, String> {
    match index {
        0 => measure(
            || {
                black_box(primes(black_box(10_000)));
                1
            },
            stop,
            deadline,
        ),
        1 => hash::<Md5>(stop, deadline),
        2 => hash::<Sha1>(stop, deadline),
        3 => hash::<Sha256>(stop, deadline),
        4 => hash::<Sha384>(stop, deadline),
        5 => hash::<Sha512>(stop, deadline),
        6 => hash::<Sm3>(stop, deadline),
        7 => encrypt::<Sm4>(stop, deadline),
        8 => encrypt::<Aes128>(stop, deadline),
        _ => encrypt::<Des>(stop, deadline),
    }
}

fn run_with_workers(
    mode: Mode,
    workers: usize,
    stop: &AtomicBool,
    progress: &AtomicUsize,
) -> Result<Report, String> {
    let mut scores = Vec::with_capacity(NAMES.len());
    for (index, name) in NAMES.iter().enumerate() {
        progress.store(index, Ordering::Relaxed);
        if stop.load(Ordering::Relaxed) {
            return Err("CPU 跑分已取消".into());
        }
        let (work, elapsed) = if workers == 1 {
            let start = Instant::now();
            let work = workload(index, stop, start + WINDOW)?;
            (work, start.elapsed())
        } else {
            thread::scope(|scope| {
                let barrier = Arc::new(Barrier::new(workers + 1));
                let start = Arc::new(OnceLock::<Instant>::new());
                let handles: Vec<_> = (0..workers)
                    .map(|_| {
                        let barrier = Arc::clone(&barrier);
                        let start = Arc::clone(&start);
                        scope.spawn(move || {
                            barrier.wait();
                            workload(index, stop, *start.get().unwrap() + WINDOW)
                        })
                    })
                    .collect();
                start.set(Instant::now()).unwrap();
                barrier.wait();
                let mut total = 0;
                for handle in handles {
                    total += handle.join().map_err(|_| "CPU 跑分线程异常退出")??;
                }
                Ok::<(usize, Duration), String>((total, start.get().unwrap().elapsed()))
            })?
        };
        let unit = if index == 0 { "次/秒" } else { "MiB/秒" };
        let scale = if index == 0 { 1.0 } else { 1048576.0 };
        let rate = work as f64 / elapsed.as_secs_f64() / scale;
        scores.push(Score { name, rate, unit });
    }
    progress.store(NAMES.len(), Ordering::Relaxed);
    Ok(Report {
        mode,
        workers,
        scores,
    })
}

pub fn run(mode: Mode, stop: &AtomicBool, progress: &AtomicUsize) -> Result<Report, String> {
    let workers = match mode {
        Mode::Single => 1,
        Mode::Multi => thread::available_parallelism().map_or(1, usize::from),
    };
    run_with_workers(mode, workers, stop, progress)
}

pub fn progress() -> Arc<AtomicUsize> {
    Arc::new(AtomicUsize::new(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prime_count_and_cancel() {
        assert_eq!(primes(100), 25);
        let stop = AtomicBool::new(true);
        assert!(run(Mode::Single, &stop, &AtomicUsize::new(0)).is_err());
    }

    #[test]
    fn all_algorithms_produce_rates() {
        for (mode, workers) in [(Mode::Single, 1), (Mode::Multi, 2)] {
            let report =
                run_with_workers(mode, workers, &AtomicBool::new(false), &AtomicUsize::new(0))
                    .unwrap();
            assert_eq!(report.workers, workers);
            assert_eq!(report.scores.len(), NAMES.len());
            for (score, name) in report.scores.iter().zip(NAMES) {
                assert_eq!(score.name, name);
                assert!(score.rate.is_finite() && score.rate > 0.0);
            }
        }
    }
}
