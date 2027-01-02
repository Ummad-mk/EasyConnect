//! A single interactive, expiring invite per agent. No digits or nonce in DNS-SD.
use super::*;
use connect_ipc::PairStage;
use tokio::sync::oneshot;
use tokio::time::timeout;

struct Advert(Option<DiscoveryService>);
impl Drop for Advert {
    fn drop(&mut self) {
        if let Some(svc) = self.0.take() {
            svc.shutdown();
        }
    }
}

struct Session {
    id: String,
    stage: Arc<Mutex<PairStage>>,
    decision: Option<oneshot::Sender<bool>>,
    task: tokio::task::JoinHandle<()>,
}

#[derive(Default)]
pub struct Controller(Mutex<Option<Session>>);

impl Controller {
    pub fn handle(
        &self,
        req: IpcRequest,
        rt: &tokio::runtime::Handle,
        identity: &Arc<Identity>,
        store: &Arc<Mutex<Store>>,
        port: u16,
        fallback: &str,
    ) -> Result<IpcResponse> {
        let mut slot = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("Pairing unavailable"))?;
        if matches!(req, IpcRequest::StartPairing) {
            if let Some(old) = slot.take() {
                old.task.abort();
            }
            let _guard = rt.enter();
            let name = store
                .lock()
                .map_err(|_| anyhow::anyhow!("Storage unavailable"))?
                .get_setting("device_name")?
                .unwrap_or_else(|| fallback.to_owned());
            let ep = TransportEndpoint::bind("0.0.0.0:0".parse()?, identity.clone())?;
            let invite = PairingInvite::generate(
                identity.fingerprint.clone(),
                SocketAddr::new(ep.local_addr()?.ip(), port),
                name.clone(),
                60,
            )?;
            let id = invite.invite_id.clone();
            let code = pairing::generate_join_code()?;
            let stage = Arc::new(Mutex::new(PairStage::Waiting {
                code: code.clone(),
                expires: invite.expires_at_unix,
                port: ep.local_addr()?.port(),
            }));
            let state = stage.clone();
            let identity = identity.clone();
            let store = store.clone();
            let (tx, rx) = oneshot::channel();
            let task = rt.spawn(async move {
                let run = async {
                    let advert = Advert(DiscoveryService::start().ok().map(|(mut svc, _)| {
                        let _ = svc.advertise(
                            &format!("ecpin-{}", &invite.invite_id[..12]),
                            ep.local_addr().unwrap().port(),
                            Visibility::Pairing,
                        );
                        svc
                    }));
                    let (conn, fp) = timeout(Duration::from_secs(60), async {
                        for _ in 0..3 {
                            let Some(Ok((conn, fp))) = ep.accept().await else {
                                continue;
                            };
                            if matches!(
                                timeout(
                                    Duration::from_secs(4),
                                    pairing::accept_code(&conn, &code, &invite)
                                )
                                .await,
                                Ok(Ok(true))
                            ) {
                                return Ok((conn, fp));
                            }
                        }
                        bail!("Too many attempts. Create a new code.")
                    })
                    .await
                    .context("Code expired. Create a new code.")??;
                    drop(advert);
                    let mut registry = InviteRegistry::default();
                    registry.register(invite);
                    let ui = state.clone();
                    let watch = conn.clone();
                    let peer = timeout(
                        Duration::from_secs(65),
                        pairing::pair_as_responder_async(
                            &conn,
                            &identity.fingerprint,
                            &name,
                            &fp,
                            &mut registry,
                            move |comparison, name| async move {
                                *ui.lock().unwrap() = PairStage::Verify { name, comparison };
                                tokio::select! {
                                    decision = rx => decision.unwrap_or(false),
                                    _ = watch.closed() => false,
                                }
                            },
                        ),
                    )
                    .await
                    .context("Verification timed out")??;
                    {
                        let db = store
                            .lock()
                            .map_err(|_| anyhow::anyhow!("Storage unavailable"))?;
                        if !db.is_trusted_fingerprint(&peer.fingerprint)? {
                            db.add_trusted_peer(
                                &peer.fingerprint.device_id(),
                                &peer.name,
                                peer.os,
                                &peer.fingerprint,
                            )?;
                        }
                    }
                    let _ = timeout(Duration::from_secs(2), conn.closed()).await;
                    Ok::<_, anyhow::Error>(format!("Paired with {}", peer.name))
                };
                let message = run.await.unwrap_or_else(|e| e.to_string());
                *state.lock().unwrap() = PairStage::Finished { message };
            });
            *slot = Some(Session {
                id,
                stage,
                decision: Some(tx),
                task,
            });
        }
        let session = slot.as_mut().context("No pairing session")?;
        let mut stage = session.stage.lock().unwrap();
        match req {
            IpcRequest::StartPairing => {}
            IpcRequest::PairStatus { session: id } if id == session.id => {}
            IpcRequest::DecidePair {
                session: id,
                accept,
            } if id == session.id => {
                if !accept {
                    session.task.abort();
                    *stage = PairStage::Finished {
                        message: "Pairing cancelled".into(),
                    };
                } else if matches!(*stage, PairStage::Verify { .. }) {
                    session
                        .decision
                        .take()
                        .context("Already decided")?
                        .send(true)
                        .map_err(|_| anyhow::anyhow!("Pairing expired"))?;
                    *stage = PairStage::Confirmed;
                }
            }
            _ => bail!("Pairing session has changed"),
        }
        Ok(IpcResponse::PairState {
            session: session.id.clone(),
            stage: stage.clone(),
        })
    }
}
