use aes::Aes128;
use aes::cipher::{BlockEncrypt, KeyInit, generic_array::GenericArray};
use des::Des;
use flate2::{Compression as GzipLevel, write::GzEncoder};
use md5::Md5;
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha384, Sha512};
use sm3::Sm3;
use sm4::Sm4;
use std::{
    hint::black_box,
    io::Write,
    sync::{
        Arc, Barrier, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use xz2::{
    stream::{LzmaOptions, Stream},
    write::XzEncoder,
};

pub const NAMES: [&str; 18] = [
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
    "gzip",
    "zstd",
    "lz4",
    "xz",
    "lzma",
    "bzip2",
    "lzo",
    "snappy",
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
    mut operation: impl FnMut() -> Result<usize, String>,
    stop: &AtomicBool,
    deadline: Instant,
) -> Result<usize, String> {
    let mut work = 0usize;
    while Instant::now() < deadline {
        if stop.load(Ordering::Relaxed) {
            return Err("CPU 跑分已取消".into());
        }
        work += operation()?;
    }
    Ok(work)
}

fn hash<D: Digest + Default>(stop: &AtomicBool, deadline: Instant) -> Result<usize, String> {
    let data = [0x5au8; 65536];
    measure(
        || {
            black_box(D::digest(black_box(&data)));
            Ok(data.len())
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
            Ok(1024 * block.len())
        },
        stop,
        deadline,
    )
}

fn compression_input() -> Vec<u8> {
    let mut data = vec![0u8; 65536];
    let mut state = 0x1234_5678u32;
    for byte in &mut data[..8192] {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        *byte = state as u8;
    }
    for index in 8192..data.len() {
        data[index] = data[index - 8192];
    }
    data
}

fn compress_once(index: usize, data: &[u8]) -> Result<Vec<u8>, String> {
    Ok(match index {
        10 => {
            let mut encoder = GzEncoder::new(Vec::new(), GzipLevel::fast());
            encoder.write_all(data).map_err(|e| e.to_string())?;
            encoder.finish().map_err(|e| e.to_string())?
        }
        11 => zstd::bulk::compress(data, 1).map_err(|e| e.to_string())?,
        12 => lz4_flex::compress_prepend_size(data),
        13 => {
            let mut encoder = XzEncoder::new(Vec::new(), 1);
            encoder.write_all(data).map_err(|e| e.to_string())?;
            encoder.finish().map_err(|e| e.to_string())?
        }
        14 => {
            let options = LzmaOptions::new_preset(1).map_err(|e| e.to_string())?;
            let stream = Stream::new_lzma_encoder(&options).map_err(|e| e.to_string())?;
            let mut encoder = XzEncoder::new_stream(Vec::new(), stream);
            encoder.write_all(data).map_err(|e| e.to_string())?;
            encoder.finish().map_err(|e| e.to_string())?
        }
        15 => {
            let mut encoder = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
            encoder.write_all(data).map_err(|e| e.to_string())?;
            encoder.finish().map_err(|e| e.to_string())?
        }
        16 => lzo1x::compress(data),
        17 => snap::raw::Encoder::new()
            .compress_vec(data)
            .map_err(|e| e.to_string())?,
        _ => unreachable!(),
    })
}

fn compress(index: usize, stop: &AtomicBool, deadline: Instant) -> Result<usize, String> {
    let data = compression_input();
    measure(
        || {
            black_box(compress_once(index, &data)?);
            Ok(data.len())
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
                Ok(1)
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
        9 => encrypt::<Des>(stop, deadline),
        _ => compress(index, stop, deadline),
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
    use std::io::Read;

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

    #[test]
    fn compression_formats_round_trip() {
        let input = compression_input();
        for (index, name) in NAMES.iter().enumerate().skip(10) {
            let compressed = compress_once(index, &input).unwrap();
            let restored = match index {
                10 => {
                    let mut output = Vec::new();
                    flate2::read::GzDecoder::new(compressed.as_slice())
                        .read_to_end(&mut output)
                        .unwrap();
                    output
                }
                11 => zstd::bulk::decompress(&compressed, input.len()).unwrap(),
                12 => lz4_flex::decompress_size_prepended(&compressed).unwrap(),
                13 | 14 => {
                    let stream = if index == 13 {
                        Stream::new_stream_decoder(u64::MAX, 0).unwrap()
                    } else {
                        Stream::new_lzma_decoder(u64::MAX).unwrap()
                    };
                    let mut output = Vec::new();
                    xz2::read::XzDecoder::new_stream(compressed.as_slice(), stream)
                        .read_to_end(&mut output)
                        .unwrap();
                    output
                }
                15 => {
                    let mut output = Vec::new();
                    bzip2::read::BzDecoder::new(compressed.as_slice())
                        .read_to_end(&mut output)
                        .unwrap();
                    output
                }
                16 => lzo1x::decompress(&compressed, input.len()).unwrap(),
                17 => snap::raw::Decoder::new()
                    .decompress_vec(&compressed)
                    .unwrap(),
                _ => unreachable!(),
            };
            assert_eq!(restored, input, "{name}");
        }
    }
}
