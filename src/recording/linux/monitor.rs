//! 录制必须有可查询初态、能在锁屏或服务失联时终止的监测源。
//! 与截图的全局通知互补：在提交线程等待就绪，不能阻塞 winit 事件循环。
use crate::{Error, Result};
use futures_lite::{StreamExt, future::or};
use std::{sync::mpsc, thread, time::Duration};
use zbus::{Connection, Proxy, zvariant::OwnedObjectPath};

pub(crate) struct Monitor {
    quit: async_channel::Sender<()>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Monitor {
    pub fn start() -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let (quit, stop) = async_channel::bounded(1);
        let worker = thread::Builder::new()
            .name("snapkit-lock-watch".into())
            .spawn(move || {
                pollster::block_on(or(
                    async {
                        let _ = stop.recv().await;
                    },
                    async {
                        // 只在建立订阅失败时尝试另一个来源。已建立的监测中断即终止本次录制。
                        if logind(&tx).await.is_err() && screensaver(&tx).await.is_err() {
                            let _ = tx.send(Err(Error::Unavailable));
                        }
                    },
                ));
            })
            .map_err(|_| Error::Unavailable)?;
        let monitor = Self {
            quit,
            worker: Some(worker),
        };
        rx.recv_timeout(Duration::from_secs(4))
            .map_err(|_| Error::Unavailable)??;
        Ok(monitor)
    }
    pub fn lost(&self) -> bool {
        self.worker
            .as_ref()
            .is_none_or(thread::JoinHandle::is_finished)
    }
}
impl Drop for Monitor {
    fn drop(&mut self) {
        self.quit.close();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

async fn logind(ready: &mpsc::Sender<Result<()>>) -> zbus::Result<()> {
    let bus = Connection::system().await?;
    let service = "org.freedesktop.login1";
    let manager = Proxy::new(
        &bus,
        service,
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )
    .await?;
    let path: OwnedObjectPath = manager
        .call("GetSessionByPID", &(std::process::id(),))
        .await?;
    let session = Proxy::new(&bus, service, path, "org.freedesktop.login1.Session").await?;
    let mut owner = session.receive_owner_changed().await?;
    let mut lock = session.receive_signal("Lock").await?;
    let mut hint = session.receive_property_changed::<bool>("LockedHint").await;
    let mut active = session.receive_property_changed::<bool>("Active").await;
    if session.get_property::<bool>("LockedHint").await?
        || !session.get_property::<bool>("Active").await?
    {
        let _ = ready.send(Err(Error::Cancelled));
        return Ok(());
    }
    let _ = ready.send(Ok(()));
    or(
        async {
            owner.next().await;
        },
        or(
            async {
                lock.next().await;
            },
            or(
                async {
                    while let Some(change) = hint.next().await {
                        if change.get().await.unwrap_or(true) {
                            break;
                        }
                    }
                },
                async {
                    while let Some(change) = active.next().await {
                        if !change.get().await.unwrap_or(false) {
                            break;
                        }
                    }
                },
            ),
        ),
    )
    .await;
    Ok(())
}
async fn screensaver(ready: &mpsc::Sender<Result<()>>) -> zbus::Result<()> {
    let bus = Connection::session().await?;
    let service = "org.freedesktop.ScreenSaver";
    let saver = Proxy::new(&bus, service, "/org/freedesktop/ScreenSaver", service).await?;
    let mut owner = saver.receive_owner_changed().await?;
    let mut signals = saver.receive_signal("ActiveChanged").await?;
    let locked: bool = saver.call("GetActive", &()).await?;
    if locked {
        let _ = ready.send(Err(Error::Cancelled));
        return Ok(());
    }
    let _ = ready.send(Ok(()));
    or(
        async {
            owner.next().await;
        },
        async {
            while let Some(msg) = signals.next().await {
                if msg.body().deserialize::<bool>().unwrap_or(true) {
                    break;
                }
            }
        },
    )
    .await;
    Ok(())
}
