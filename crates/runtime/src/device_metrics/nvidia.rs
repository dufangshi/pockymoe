//! One demand-driven NVML session per device monitor. A stuck driver must not
//! block Tokio shutdown or accumulate blocking tasks on later snapshots.
use super::{hardware::power, percent};
use nvml_wrapper::Nvml;
use pockymoe_protocol::GpuMetricsDto;
use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
use std::time::Duration;
use tokio::{sync::oneshot, time::Instant};

type Request = oneshot::Sender<Vec<GpuMetricsDto>>;
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const RETRY_DELAY: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(super) struct Collector {
    worker: Option<SyncSender<Request>>,
    retry_after: Option<Instant>,
}

impl Collector {
    pub(super) async fn sample(&mut self) -> Vec<GpuMetricsDto> {
        self.sample_with(open, read).await
    }

    async fn sample_with<S>(
        &mut self,
        open: impl FnOnce() -> Option<S> + Send + 'static,
        read: impl Fn(&S) -> Vec<GpuMetricsDto> + Send + 'static,
    ) -> Vec<GpuMetricsDto> {
        if self.retry_after.is_some_and(|at| Instant::now() < at) {
            return vec![];
        }
        if self.worker.is_none() {
            self.worker = start_worker(open, read);
        }
        let (reply, result) = oneshot::channel();
        if let Some(worker) = &self.worker {
            match worker.try_send(reply) {
                Ok(()) => match tokio::time::timeout(PROBE_TIMEOUT, result).await {
                    Ok(Ok(gpus)) => {
                        self.retry_after = None;
                        return gpus;
                    }
                    Ok(Err(_)) => self.worker = None,
                    // Keep the existing worker. NVML calls cannot be cancelled.
                    Err(_) => {}
                },
                Err(TrySendError::Disconnected(_)) => self.worker = None,
                Err(TrySendError::Full(_)) => {}
            }
        }
        self.retry_after = Some(Instant::now() + RETRY_DELAY);
        vec![]
    }
}

fn start_worker<S>(
    open: impl FnOnce() -> Option<S> + Send + 'static,
    read: impl Fn(&S) -> Vec<GpuMetricsDto> + Send + 'static,
) -> Option<SyncSender<Request>> {
    let (tx, rx) = sync_channel::<Request>(1);
    std::thread::Builder::new()
        .name("nvml".into())
        .spawn(move || {
            let Some(session) = open() else { return };
            // Closing the monitor drops the sender, ending this loop. Dropping
            // Nvml balances nvmlInit_v2 with nvmlShutdown on the worker thread.
            for request in rx {
                if request.is_closed() {
                    continue;
                }
                let gpus = read(&session);
                if gpus.is_empty() {
                    // No accessible devices, or the driver was reset. Close the
                    // session before signalling that a new worker can be started.
                    drop(session);
                    break;
                }
                let _ = request.send(gpus);
            }
        })
        .ok()?;
    Some(tx)
}

#[cfg(target_os = "linux")]
fn open() -> Option<Nvml> {
    Nvml::init().ok().or_else(|| {
        Nvml::builder()
            .lib_path("/usr/lib/wsl/lib/libnvidia-ml.so.1".as_ref())
            .init()
            .ok()
    })
}

#[cfg(windows)]
fn open() -> Option<Nvml> {
    // Use the driver's system locations, never DLLs in the working directory.
    [
        ("SystemRoot", r"System32\nvml.dll"),
        ("ProgramW6432", r"NVIDIA Corporation\NVSMI\nvml.dll"),
        ("ProgramFiles", r"NVIDIA Corporation\NVSMI\nvml.dll"),
    ]
    .into_iter()
    .find_map(|(root, suffix)| {
        let path = std::path::PathBuf::from(std::env::var_os(root)?).join(suffix);
        if !path.is_absolute() {
            return None;
        }
        Nvml::builder().lib_path(path.as_os_str()).init().ok()
    })
}

fn read(session: &Nvml) -> Vec<GpuMetricsDto> {
    (0..session.device_count().unwrap_or_default())
        .filter_map(|index| {
            let device = session.device_by_index(index).ok()?;
            let id = device.uuid().ok()?;
            let name = device
                .name()
                .unwrap_or_else(|_| format!("NVIDIA GPU {index}"));
            let utilization = device.utilization_rates().ok().map(|rates| rates.gpu);
            let memory = device.memory_info().ok().map(|m| (m.used, m.total));
            Some(metrics(
                id,
                name,
                utilization,
                memory,
                device.power_usage().ok(),
            ))
        })
        .collect()
}

fn metrics(
    id: String,
    name: String,
    utilization: Option<u32>,
    memory: Option<(u64, u64)>,
    milliwatts: Option<u32>,
) -> GpuMetricsDto {
    GpuMetricsDto {
        id,
        name,
        usage_percent: utilization.and_then(|n| percent(n.into())),
        used_memory_bytes: memory.map(|(used, _)| used),
        total_memory_bytes: memory.map(|(_, total)| total),
        power: power(
            milliwatts.map(|mw| f64::from(mw) / 1000.0),
            "NVIDIA NVML · board power",
        ),
        source: "NVIDIA NVML".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gpu() -> GpuMetricsDto {
        metrics(
            "GPU-a".into(),
            "NVIDIA, Test".into(),
            Some(0),
            Some((1025, 8192)),
            Some(120_500),
        )
    }

    #[test]
    fn readings_keep_bytes_convert_milliwatts_and_preserve_missing_fields() {
        let card = gpu();
        assert_eq!(card.id, "GPU-a");
        assert_eq!(card.name, "NVIDIA, Test");
        assert_eq!(card.used_memory_bytes, Some(1025));
        assert_eq!(card.total_memory_bytes, Some(8192));
        assert_eq!(card.usage_percent, Some(0.0));
        assert_eq!(card.power.watts, Some(120.5));
        let partial = metrics("GPU-b".into(), "RTX".into(), None, None, None);
        assert_eq!(partial.usage_percent, None);
        assert_eq!(partial.used_memory_bytes, None);
        assert_eq!(partial.total_memory_bytes, None);
        assert_eq!(partial.power.watts, None);
        assert!(partial.power.reason.is_some());
    }

    #[tokio::test]
    async fn shared_session_is_reused_then_dropped_with_the_collector() {
        let mut collector = Collector::default();
        let (closed, mut dropped) = oneshot::channel::<()>();
        let cards = collector
            .sample_with(move || Some(closed), |_| vec![gpu(), gpu()])
            .await;
        assert_eq!(cards.len(), 2);
        assert_eq!(
            collector.sample_with(|| None::<()>, |_| vec![]).await.len(),
            2
        );
        assert_eq!(dropped.try_recv(), Err(oneshot::error::TryRecvError::Empty));
        drop(collector);
        assert!(tokio::time::timeout(PROBE_TIMEOUT, dropped)
            .await
            .unwrap()
            .is_err());
    }

    #[tokio::test]
    async fn missing_or_lost_driver_backs_off_and_recovers() {
        let mut collector = Collector::default();
        assert!(collector
            .sample_with(|| None::<()>, |_| vec![gpu()])
            .await
            .is_empty());
        assert!(collector
            .sample_with(|| Some(()), |_| vec![gpu()])
            .await
            .is_empty());
        collector.retry_after = None;
        assert!(collector
            .sample_with(|| Some(()), |_| vec![])
            .await
            .is_empty());
        assert!(collector.worker.is_none());
        collector.retry_after = None;
        assert_eq!(
            collector
                .sample_with(|| Some(()), |_| vec![gpu()])
                .await
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn stuck_driver_times_out_without_spawning_more_workers() {
        let mut collector = Collector::default();
        let (release, wait) = sync_channel::<()>(1);
        let (started, ready) = oneshot::channel();
        {
            let sample = collector.sample_with(
                move || {
                    let _ = started.send(());
                    wait.recv().ok()
                },
                |_| vec![gpu()],
            );
            tokio::pin!(sample);
            tokio::select! {
                _ = ready => {}
                _ = &mut sample => panic!("probe finished before initialization"),
            }
            tokio::time::pause();
            tokio::time::advance(PROBE_TIMEOUT).await;
            assert!(sample.await.is_empty());
        }
        assert!(collector.worker.is_some());
        tokio::time::advance(RETRY_DELAY).await;
        assert!(collector
            .sample_with(|| Some(()), |_| vec![gpu()])
            .await
            .is_empty());
        assert!(collector.worker.is_some());
        release.send(()).unwrap();
    }

    #[tokio::test]
    #[ignore = "requires a visible NVIDIA device and driver"]
    async fn live_nvml_repeated_sampling() {
        let mut collector = Collector::default();
        let first = collector.sample().await;
        assert!(!first.is_empty());
        for card in &first {
            println!(
                "{}: {:?}% GPU, {:?}/{:?} bytes, {:?} W",
                card.name,
                card.usage_percent,
                card.used_memory_bytes,
                card.total_memory_bytes,
                card.power.watts
            );
        }
        for _ in 0..1000 {
            let cards = collector.sample().await;
            assert_eq!(cards.len(), first.len());
            assert_eq!(cards[0].id, first[0].id);
        }
    }
}
