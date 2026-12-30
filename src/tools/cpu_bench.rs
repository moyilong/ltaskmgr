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
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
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

fn measure(mut operation: impl FnMut() -> usize, stop: &AtomicBool) -> Result<f64, String> {
    let start = Instant::now();
    let mut work = 0usize;
    while start.elapsed() < WINDOW {
        if stop.load(Ordering::Relaxed) {
            return Err("CPU 跑分已取消".into());
        }
        work += operation();
    }
    Ok(work as f64 / start.elapsed().as_secs_f64())
}

fn hash<D: Digest + Default>(stop: &AtomicBool) -> Result<f64, String> {
    let data = [0x5au8; 65536];
    measure(
        || {
            black_box(D::digest(black_box(&data)));
            data.len()
        },
        stop,
    )
}

fn encrypt<C: BlockEncrypt + KeyInit>(stop: &AtomicBool) -> Result<f64, String> {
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
    )
}

pub fn run(stop: &AtomicBool, progress: &AtomicUsize) -> Result<Vec<Score>, String> {
    let mut scores = Vec::with_capacity(NAMES.len());
    for (index, name) in NAMES.iter().enumerate() {
        progress.store(index, Ordering::Relaxed);
        let (rate, unit) = match index {
            0 => (
                measure(
                    || {
                        black_box(primes(black_box(10_000)));
                        1
                    },
                    stop,
                )?,
                "次/秒",
            ),
            1 => (hash::<Md5>(stop)? / 1048576.0, "MiB/秒"),
            2 => (hash::<Sha1>(stop)? / 1048576.0, "MiB/秒"),
            3 => (hash::<Sha256>(stop)? / 1048576.0, "MiB/秒"),
            4 => (hash::<Sha384>(stop)? / 1048576.0, "MiB/秒"),
            5 => (hash::<Sha512>(stop)? / 1048576.0, "MiB/秒"),
            6 => (hash::<Sm3>(stop)? / 1048576.0, "MiB/秒"),
            7 => (encrypt::<Sm4>(stop)? / 1048576.0, "MiB/秒"),
            8 => (encrypt::<Aes128>(stop)? / 1048576.0, "MiB/秒"),
            _ => (encrypt::<Des>(stop)? / 1048576.0, "MiB/秒"),
        };
        scores.push(Score { name, rate, unit });
    }
    progress.store(NAMES.len(), Ordering::Relaxed);
    Ok(scores)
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
        assert!(run(&stop, &AtomicUsize::new(0)).is_err());
    }

    #[test]
    fn all_algorithms_produce_rates() {
        let scores = run(&AtomicBool::new(false), &AtomicUsize::new(0)).unwrap();
        assert_eq!(scores.len(), NAMES.len());
        for (score, name) in scores.iter().zip(NAMES) {
            assert_eq!(score.name, name);
            assert!(score.rate.is_finite() && score.rate > 0.0);
        }
    }
}
