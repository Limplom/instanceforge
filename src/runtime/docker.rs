//! Umsetzung der Laufzeit über die Docker-Schnittstelle. Läuft mit Docker und mit Podman ohne Root (dessen
//! Docker-kompatibler Socket); Unterschiede zwischen beiden stehen nur in `connect` und in den Zweigen `podman` von `config`.
use super::{ContainerSpec, Runtime, Usage};
use crate::error::{Error, Result};
use async_trait::async_trait;
use axum::http::StatusCode;
use bollard::{
    container::LogOutput,
    errors::Error as ApiError,
    models::{
        ContainerCreateBody, HostConfig, HostConfigLogConfig, Mount, MountType, NetworkCreateRequest, PortBinding,
        RestartPolicy, RestartPolicyNameEnum,
    },
    query_parameters::{
        AttachContainerOptionsBuilder, CreateContainerOptionsBuilder, KillContainerOptionsBuilder,
        ListContainersOptionsBuilder, LogsOptionsBuilder, RemoveContainerOptionsBuilder,
        StatsOptionsBuilder,
    },
};
use futures_util::{StreamExt, stream, stream::BoxStream};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    net::SocketAddr,
    os::unix::fs::MetadataExt,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{io::AsyncWriteExt, sync::{OwnedMutexGuard, mpsc}, time::timeout};

/// Nur Container und Netze mit dem Label der eigenen Instanz werden angefasst.
const INSTANCE: &str = "instanceforge.instance";
const SERVER: &str = "instanceforge.server";
const ROLE: &str = "instanceforge.role";
/// Längere Ausgabezeilen werden in Stücke dieser Größe geteilt.
const MAX_LINE: usize = 8 * 1024;
const MAX_PIDS: i64 = 1024;
/// So beginnt die Netzschnittstelle jedes Panels. Daran erkennt `netguard.sh`, für wen seine Regeln gelten.
const BRIDGE: &str = "iforge-";

#[derive(Clone)]
pub struct Docker(Arc<Inner>);

struct Inner {
    client: bollard::Docker,
    instance: String,
    /// `uid:gid` des Panels, damit Dateien im Serverordner ihm gehören.
    user: String,
    podman: bool,
    host_memory: u64,
    host_cores: u32,
    /// Podman verträgt gleichzeitiges Anlegen schlecht.
    creating: tokio::sync::Mutex<()>,
    /// Je Server darf nur ein Start oder Auftrag gleichzeitig laufen.
    locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Letzte Messung je Container: Zeitpunkt, verbrauchte CPU-Zeit in ns, Prozent.
    cpu: Mutex<HashMap<String, (Instant, u64, f64)>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Role { Server, Job, /** Auftrag mit Terminal */ Dialog }
impl Role {
    fn label(self) -> &'static str { if self == Role::Server { "server" } else { "job" } }
}

struct Found { id: String, running: bool, exit_code: i64, out_of_memory: bool }

impl Docker {
    /// Verbindet über `DOCKER_HOST`, sonst über den Docker-Socket, sonst über den Podman-Socket des Benutzers.
    /// `instance` (Kleinbuchstaben, Ziffern, `-`) trennt mehrere Panels auf einem Rechner und muss über Neustarts
    /// gleich bleiben. Reste abgebrochener Aufträge dieser Instanz werden entfernt; Server laufen weiter.
    pub async fn connect(instance: &str) -> Result<Self> {
        if instance.is_empty() || instance.len() > 40 || instance.starts_with('-')
            || !instance.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(Error::bad("Ungültige Instanzkennung"));
        }
        let hosts = match std::env::var("DOCKER_HOST") {
            Ok(host) if !host.is_empty() => vec![host],
            _ => std::iter::once("unix:///var/run/docker.sock".to_string())
                .chain(std::env::var("XDG_RUNTIME_DIR").map(|dir| format!("unix://{dir}/podman/podman.sock")))
                .collect(),
        };
        let mut found = None;
        for host in &hosts {
            let Ok(client) = bollard::Docker::connect_with_host(host) else { continue };
            match client.version().await {
                Ok(version) => { found = Some((client, version)); break }
                Err(e) => tracing::warn!("{host}: {e}"),
            }
        }
        let (client, version) = found.ok_or_else(|| {
            unavailable(format!("Weder Docker noch Podman erreichbar (versucht: {})", hosts.join(", ")))
        })?;
        let podman = version.components.unwrap_or_default().iter().any(|c| c.name.contains("Podman"));
        let info = client.info().await.map_err(api)?;
        let security = info.security_options.unwrap_or_default();
        let has = |name: &str| security.iter().any(|o| o.contains(name));
        let rootless = has("rootless");
        if !podman && (rootless || has("name=userns")) {
            // Dort gehört dem Panel nur, was Root im Container schreibt. Docker kennt kein keep-id.
            return Err(unavailable("Docker mit eigenem Benutzer-Namensraum (rootless, userns-remap) wird nicht unterstützt. Bitte Podman ohne Root verwenden"));
        }
        if podman && !rootless {
            return Err(unavailable("Podman wird nur ohne Root unterstützt"));
        }
        // /proc/self gehört dem Benutzer, unter dem das Panel läuft
        let me = std::fs::metadata("/proc/self")?;
        if me.uid() == 0 {
            return Err(unavailable("Das Panel darf nicht als Root laufen, sonst liefen auch die Server als Root"));
        }
        let docker = Self(Arc::new(Inner {
            client,
            instance: instance.into(),
            user: format!("{}:{}", me.uid(), me.gid()),
            podman,
            host_memory: info.mem_total.unwrap_or(0).max(0) as u64,
            host_cores: info.ncpu.unwrap_or(1).max(1) as u32,
            creating: Default::default(),
            locks: Mutex::default(),
            cpu: Mutex::default(),
        }));
        for (id, _) in docker.list(Role::Job, true).await? { docker.delete(&id).await?; }
        Ok(docker)
    }

    async fn signal(&self, server: &str, signal: &str) -> Result<()> {
        let Some(found) = self.find(server, Role::Server).await?.filter(|c| c.running) else { return Ok(()) };
        let options = KillContainerOptionsBuilder::new().signal(signal).build();
        match self.0.client.kill_container(&found.id, Some(options)).await {
            // Gerade von selbst beendet
            Err(e) if !matches!(status(&e), Some(404 | 409)) => Err(api(e)),
            _ => Ok(()),
        }
    }

    /// Instanz enthält weder `.` noch `_`, die Namen sind also eindeutig.
    fn name(&self, server: &str, role: Role) -> Result<String> {
        if server.is_empty() || server.len() > 64
            || !server.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        {
            return Err(Error::bad("Ungültiger Servername"));
        }
        let separator = if role == Role::Server { '.' } else { '_' };
        Ok(format!("{}{separator}{server}", self.0.instance))
    }

    fn labels(&self, server: &str, role: Role) -> HashMap<String, String> {
        [(INSTANCE, self.0.instance.as_str()), (SERVER, server), (ROLE, role.label())]
            .map(|(k, v)| (k.into(), v.into())).into()
    }

    async fn lock(&self, server: &str) -> Result<OwnedMutexGuard<()>> {
        let lock = self.0.locks.lock().unwrap().entry(server.into()).or_default().clone();
        // Kurz warten: Das Aufräumen nach einem abgebrochenen Auftrag dauert einen Moment
        timeout(Duration::from_secs(10), lock.lock_owned()).await
            .map_err(|_| Error::conflict("Für diesen Server läuft bereits ein Vorgang"))
    }

    /// Container suchen. Fremde Container gleichen Namens gelten als nicht vorhanden.
    async fn find(&self, server: &str, role: Role) -> Result<Option<Found>> {
        let c = match self.0.client.inspect_container(&self.name(server, role)?, None).await {
            Ok(c) => c,
            Err(e) if status(&e) == Some(404) => return Ok(None),
            Err(e) => return Err(api(e)),
        };
        let labels = c.config.and_then(|c| c.labels).unwrap_or_default();
        if self.labels(server, role).iter().any(|(k, v)| labels.get(k) != Some(v)) { return Ok(None) }
        let state = c.state.unwrap_or_default();
        Ok(c.id.map(|id| Found {
            id,
            running: state.running.unwrap_or(false),
            exit_code: state.exit_code.unwrap_or(-1),
            out_of_memory: state.oom_killed.unwrap_or(false),
        }))
    }

    async fn existing(&self, server: &str) -> Result<Found> {
        self.find(server, Role::Server).await?.ok_or_else(|| Error::not_found("Der Server wurde noch nicht gestartet"))
    }

    /// Eigene Container als (Id, Servername); ohne `all` nur laufende.
    async fn list(&self, role: Role, all: bool) -> Result<Vec<(String, String)>> {
        let labels = vec![format!("{INSTANCE}={}", self.0.instance), format!("{ROLE}={}", role.label())];
        let options = ListContainersOptionsBuilder::new().all(all).filters(&HashMap::from([("label", labels)])).build();
        let list = self.0.client.list_containers(Some(options)).await.map_err(api)?;
        Ok(list.into_iter().filter_map(|c| Some((c.id?, c.labels?.remove(SERVER)?))).collect())
    }

    async fn delete(&self, id: &str) -> Result<()> {
        self.0.cpu.lock().unwrap().remove(id);
        let options = RemoveContainerOptionsBuilder::new().force(true).v(true).build();
        match self.0.client.remove_container(id, Some(options)).await {
            // 409: wird gerade schon entfernt
            Err(e) if !matches!(status(&e), Some(404 | 409)) => Err(api(e)),
            _ => Ok(()),
        }
    }

    /// Podman: `pasta` gibt jedem Container einen eigenen Netz-Namensraum und lässt die Adressen der Spieler
    /// sichtbar; der Zusatz sperrt den Weg über `host.containers.internal` zum Rechner.
    /// Docker: ein Netz je Panel, in dem Container einander nicht erreichen.
    async fn network(&self) -> Result<String> {
        if self.0.podman { return Ok("pasta:--map-guest-addr,none".into()) }
        const ICC: &str = "com.docker.network.bridge.enable_icc";
        let name = self.0.instance.clone();
        let mut failed = None;
        for _ in 0..2 {
            match self.0.client.inspect_network(&name, None).await {
                Ok(net) => {
                    let ours = net.labels.unwrap_or_default().get(INSTANCE) == Some(&self.0.instance);
                    let closed = net.options.unwrap_or_default().get(ICC).is_some_and(|v| v == "false");
                    if ours && closed { return Ok(name) }
                    return Err(Error::conflict(format!("Das Netz „{name}“ gehört nicht zum Panel")));
                }
                Err(e) if status(&e) == Some(404) => {}
                Err(e) => return Err(api(e)),
            }
            if let Some(e) = failed { return Err(api(e)) }
            let request = NetworkCreateRequest {
                name: name.clone(),
                driver: Some("bridge".into()),
                options: Some(HashMap::from([(ICC.into(), "false".into()), ("com.docker.network.bridge.name".into(), bridge(&name))])),
                labels: Some(HashMap::from([(INSTANCE.into(), self.0.instance.clone())])),
                ..Default::default()
            };
            // Ein Fehler kann auch heißen, dass ein anderer Start es gleichzeitig angelegt hat: noch einmal nachsehen
            failed = self.0.client.create_network(request).await.err();
        }
        Err(unavailable("Das Netz für die Server konnte nicht angelegt werden"))
    }

    fn config(&self, spec: &ContainerSpec, role: Role, network: String) -> Result<ContainerCreateBody> {
        // Der Spielserver ist fremder Code und darf die Anmeldung nie sehen
        if role == Role::Server && spec.account.is_some() { return Err(Error::bad("Ein Server bekommt keinen Kontoordner")); }
        let mut mounts = vec![bind(&spec.files, "/server", "Serverordner")?];
        if let Some(account) = &spec.account { mounts.push(bind(account, "/account", "Kontoordner")?); }
        // Aufträge brauchen keine Ports; sie wären sonst belegt, wenn der Server noch läuft
        let ports: BTreeSet<String> = spec.ports.iter().filter(|_| role == Role::Server)
            .flat_map(|p| [format!("{p}/tcp"), format!("{p}/udp")]).collect();
        let bindings = ports.iter().map(|p| {
            let host_port = p.split('/').next().map(Into::into);
            (p.clone(), Some(vec![PortBinding { host_port, ..Default::default() }]))
        }).collect();
        let mut tmp = String::from("rw,exec,nosuid,nodev,size=256m,mode=1777");
        if self.0.podman { tmp += ",notmpcopyup"; }
        let mut env = BTreeMap::from([("HOME", if spec.account.is_some() { "/account" } else { "/server" })]);
        // Sonst zeigen Konsole und Logs UTC statt der Zeit des Rechners
        let zone = std::fs::read_link("/etc/localtime").ok().and_then(|p| Some(p.to_str()?.split_once("zoneinfo/")?.1.to_owned()));
        if let Some(zone) = &zone { env.insert("TZ", zone); }
        env.extend(spec.env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        // Ohne eigene Grenze bleibt dem Rechner ein Zehntel, damit ein Server nicht alles mitreißt
        let memory = spec.memory_bytes.unwrap_or(self.0.host_memory / 10 * 9) as i64;
        let cores = spec.cores.filter(|c| *c > 0).map(|c| c.min(self.0.host_cores));
        Ok(ContainerCreateBody {
            image: Some(spec.image.clone()),
            cmd: Some(spec.command.clone()),
            env: Some(env.into_iter().map(|(k, v)| format!("{k}={v}")).collect()),
            user: Some(self.0.user.clone()),
            working_dir: Some(if spec.account.is_some() { "/" } else { "/server" }.into()),
            labels: Some(self.labels(&spec.server, role)),
            // stdin bleibt offen, auch wenn sich niemand (mehr) verbindet
            open_stdin: Some(role != Role::Job),
            tty: Some(role == Role::Dialog),
            stdin_once: Some(false),
            // Gilt, wenn der Rechner oder Docker herunterfährt: beenden wie `interrupt`, mit Zeit zum Speichern
            stop_signal: (role == Role::Server).then(|| "SIGINT".into()),
            stop_timeout: (role == Role::Server).then_some(60),
            exposed_ports: Some(ports.into_iter().collect()),
            host_config: Some(HostConfig {
                mounts: Some(mounts),
                readonly_rootfs: Some(true),
                // Ausführbar: Java-Bibliotheken entpacken hier nativen Code. Zählt zum RAM des Containers.
                tmpfs: Some(HashMap::from([("/tmp".into(), tmp)])),
                privileged: Some(false),
                cap_drop: Some(vec!["ALL".into()]),
                security_opt: Some(vec!["no-new-privileges".into()]),
                ipc_mode: Some("private".into()),
                // Podman ohne Root: das Panel hat im Container dieselbe UID, sonst gehörten die Dateien einer Unter-UID
                userns_mode: self.0.podman.then(|| self.0.user.replacen(':', ",gid=", 1)).map(|ids| format!("keep-id:uid={ids}")),
                pids_limit: Some(MAX_PIDS),
                memory: Some(memory),
                // Gleich dem RAM heißt: kein Swap
                memory_swap: Some(memory),
                nano_cpus: cores.map(|c| i64::from(c) * 1_000_000_000),
                log_config: Some(if role == Role::Dialog { HostConfigLogConfig { typ: Some("none".into()), config: None } } else { HostConfigLogConfig {
                    typ: Some("json-file".into()),
                    config: Some([("max-size", "10m"), ("max-file", "2")].map(|(k, v)| (k.into(), v.into())).into()),
                } }),
                network_mode: Some(network),
                port_bindings: Some(bindings),
                restart_policy: Some(RestartPolicy { name: Some(RestartPolicyNameEnum::NO), maximum_retry_count: None }),
                ..Default::default()
            }),
            ..Default::default()
        })
    }

    async fn create(&self, spec: &ContainerSpec, role: Role) -> Result<String> {
        let name = self.name(&spec.server, role)?;
        if let Some(old) = self.find(&spec.server, role).await? {
            if old.running { return Err(Error::conflict("Der Server läuft bereits")) }
            self.delete(&old.id).await?;
        }
        // Installation und Betrieb nie gleichzeitig im selben Ordner; den umgekehrten Fall verhindert `lock`
        if role != Role::Server && self.find(&spec.server, Role::Server).await?.is_some_and(|c| c.running) {
            return Err(Error::conflict("Der Server läuft noch. Bitte zuerst stoppen"));
        }
        let config = self.config(spec, role, self.network().await?)?;
        let options = CreateContainerOptionsBuilder::new().name(&name).build();
        let _one_at_a_time = self.0.creating.lock().await;
        match self.0.client.create_container(Some(options), config).await {
            Ok(created) => Ok(created.id),
            Err(e) if status(&e) == Some(404) =>
                Err(Error::conflict(format!("Das Image „{}“ fehlt. Es muss zuerst gebaut werden, siehe images/README.md", spec.image))),
            Err(e) if status(&e) == Some(409) =>
                Err(Error::conflict(format!("Ein fremder Container mit dem Namen „{name}“ ist im Weg"))),
            Err(e) => Err(api(e)),
        }
    }

    async fn start_now(&self, spec: &ContainerSpec) -> Result<()> {
        let _lock = self.lock(&spec.server).await?;
        let id = self.create(spec, Role::Server).await?;
        if let Err(e) = self.0.client.start_container(&id, None).await {
            self.delete(&id).await?;
            let text = e.to_string();
            if ["port is already allocated", "address already in use", "ports are not available"].iter().any(|t| text.contains(t)) {
                let ports: Vec<_> = spec.ports.iter().map(u16::to_string).collect();
                return Err(Error::conflict(format!("Port bereits belegt ({})", ports.join(", "))));
            }
            return Err(api(e));
        }
        Ok(())
    }

    async fn create_job(&self, spec: &ContainerSpec, role: Role) -> Result<Job> {
        let lock = self.lock(&spec.server).await?;
        let id = self.create(spec, role).await?;
        Ok(Job(Some((self.clone(), id, lock))))
    }

    async fn exit_code(&self, id: &str) -> Result<i64> {
        loop {
            let error = match self.0.client.wait_container(id, None).next().await {
                Some(Ok(end)) => return Ok(end.status_code),
                // So meldet bollard jeden Exit-Code über 0
                Some(Err(ApiError::DockerContainerWaitError { code, .. })) => return Ok(code),
                Some(Err(e)) => Some(e),
                None => None,
            };
            // Verbindung abgerissen oder Zeitüberschreitung: nachsehen und weiter warten
            let state = self.0.client.inspect_container(id, None).await.map_err(api)?.state.unwrap_or_default();
            if state.running != Some(true) { return Ok(state.exit_code.unwrap_or(-1)) }
            tracing::debug!("Warten auf {id} unterbrochen: {error:?}");
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    /// Verbrauchte CPU-Zeit in ns, belegter RAM und auf die Platte geschriebene Bytes.
    async fn sample(&self, id: &str) -> Result<Option<(Instant, u64, u64, u64)>> {
        let options = StatsOptionsBuilder::new().stream(false).one_shot(true).build();
        let stats = match self.0.client.stats(id, Some(options)).next().await {
            Some(Ok(stats)) => stats,
            // Inzwischen beendet oder entfernt
            Some(Err(e)) if matches!(status(&e), Some(404 | 409)) => return Ok(None),
            Some(Err(e)) => return Err(api(e)),
            None => return Ok(None),
        };
        // Mit LVM oder Verschlüsselung zählt dasselbe auf mehreren Geräten
        let written = stats.blkio_stats.and_then(|b| b.io_service_bytes_recursive).unwrap_or_default().into_iter()
            .filter(|e| e.op.as_deref().is_some_and(|op| op.eq_ignore_ascii_case("write"))).filter_map(|e| e.value).max().unwrap_or(0);
        let (Some(cpu), Some(memory)) = (stats.cpu_stats.and_then(|c| c.cpu_usage?.total_usage), stats.memory_stats)
            else { return Ok(None) };
        // Wie `docker stats`: Dateipuffer, die der Kernel jederzeit freigeben kann, zählen nicht (cgroup v2 und v1)
        let details = memory.stats.unwrap_or_default();
        let cache = details.get("inactive_file").or(details.get("total_inactive_file")).copied().unwrap_or(0);
        Ok(memory.usage.map(|used| (Instant::now(), cpu, used.saturating_sub(cache), written)))
    }
}

/// Container eines Auftrags. Wird immer entfernt, auch wenn das Future vorher verworfen wird.
struct Job(Option<(Docker, String, OwnedMutexGuard<()>)>);
impl Job {
    fn id(&self) -> &str { self.0.as_ref().map_or("", |job| &job.1) }
    async fn finish(mut self) {
        if let Some((docker, id, lock)) = self.0.take() {
            // Als eigene Aufgabe, damit auch ein Abbruch an dieser Stelle nichts liegen lässt
            let _ = tokio::spawn(Self::remove(docker, id, lock)).await;
        }
    }
    async fn remove(docker: Docker, id: String, _lock: OwnedMutexGuard<()>) {
        if let Err(e) = docker.delete(&id).await { tracing::warn!("Auftrag {id} nicht entfernt: {e}"); }
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        let Some((docker, id, lock)) = self.0.take() else { return };
        // Ohne tokio (Panel endet) räumt der nächste Start in `connect` auf
        if let Ok(tokio) = tokio::runtime::Handle::try_current() { tokio.spawn(Self::remove(docker, id, lock)); }
    }
}

#[async_trait]
impl Runtime for Docker {
    async fn start(&self, spec: &ContainerSpec) -> Result<()> {
        // Eigene Aufgabe: Bricht der Browser die Anfrage ab, bleibt kein halb gestarteter Container zurück
        let (docker, spec) = (self.clone(), spec.clone());
        tokio::spawn(async move { docker.start_now(&spec).await }).await.map_err(Error::internal)?
    }

    async fn run(&self, spec: &ContainerSpec, line: &(dyn Fn(String) + Send + Sync)) -> Result<i64> {
        let (docker, owned) = (self.clone(), spec.clone());
        let job = tokio::spawn(async move { docker.create_job(&owned, Role::Job).await }).await.map_err(Error::internal)??;
        let result = async {
            // Vor dem Start verbinden, damit keine Zeile fehlt
            let options = AttachContainerOptionsBuilder::new().stream(true).stdout(true).stderr(true).build();
            let output = self.0.client.attach_container(job.id(), Some(options)).await.map_err(api)?.output;
            self.0.client.start_container(job.id(), None).await.map_err(api)?;
            let mut lines = lines(output, VecDeque::new());
            while let Some(text) = lines.next().await { line(text); }
            self.exit_code(job.id()).await
        }.await;
        job.finish().await;
        result
    }

    async fn talk(&self, spec: &ContainerSpec, mut input: mpsc::Receiver<String>, output: mpsc::Sender<Vec<u8>>) -> Result<i64> {
        let (docker, owned) = (self.clone(), spec.clone());
        let job = tokio::spawn(async move { docker.create_job(&owned, Role::Dialog).await }).await.map_err(Error::internal)??;
        let result = async {
            let options = AttachContainerOptionsBuilder::new().stream(true).stdin(true).stdout(true).stderr(true).build();
            let mut terminal = self.0.client.attach_container(job.id(), Some(options)).await.map_err(api)?;
            self.0.client.start_container(job.id(), None).await.map_err(api)?;
            loop {
                tokio::select! {
                    chunk = terminal.output.next() => match chunk {
                        Some(Ok(chunk)) => { let _ = output.send(chunk.into_bytes().to_vec()).await; }
                        Some(Err(e)) => { tracing::warn!("Ausgabe abgebrochen: {e}"); break }
                        None => break,
                    },
                    Some(text) = input.recv() => {
                        terminal.input.write_all(text.as_bytes()).await?;
                        terminal.input.flush().await?;
                    }
                }
            }
            self.exit_code(job.id()).await
        }.await;
        job.finish().await;
        result
    }

    async fn input(&self, server: &str, text: &str) -> Result<()> {
        if text.contains(['\n', '\r']) { return Err(Error::bad("Nur eine Zeile auf einmal")) }
        // Steuerzeichen könnten die Verbindung trennen (Strg-P, Strg-Q)
        let text: String = text.chars().filter(|c| !c.is_control() || *c == '\t').collect();
        let found = self.existing(server).await?;
        // Bei Podman löscht eine Verbindung zu einem beendeten Container dessen Exit-Code
        if !found.running { return Err(Error::conflict("Der Server läuft nicht")) }
        // Je Eingabe eine eigene Verbindung: So ist nach einem Neustart des Panels nichts wiederherzustellen
        let options = AttachContainerOptionsBuilder::new().stream(true).stdin(true).build();
        let mut console = self.0.client.attach_container(&found.id, Some(options)).await.map_err(api)?;
        let send = async {
            console.input.write_all(format!("{text}\n").as_bytes()).await?;
            console.input.flush().await?;
            console.input.shutdown().await?;
            // Die Gegenseite schließt, sobald alles im Container angekommen ist
            while console.output.next().await.is_some_and(|r| r.is_ok()) {}
            std::io::Result::Ok(())
        };
        match timeout(Duration::from_secs(5), send).await {
            Ok(done) => Ok(done?),
            Err(_) => Err(Error::conflict("Der Server nimmt gerade keine Eingaben an")),
        }
    }

    async fn output(&self, server: &str, tail: usize) -> Result<BoxStream<'static, String>> {
        let found = self.existing(server).await?;
        let options = LogsOptionsBuilder::new().follow(true).stdout(true).stderr(true).tail(&tail.to_string()).build();
        let mut logs = self.0.client.logs(&found.id, Some(options)).boxed();
        // Der Stream fragt erst beim ersten Lesen an. Kurz anlesen, damit „ab jetzt“ stimmt
        let first = match timeout(Duration::from_millis(100), logs.next()).await {
            Ok(Some(Ok(chunk))) => VecDeque::from([chunk]),
            Ok(Some(Err(e))) => return Err(api(e)),
            Ok(None) => return Ok(stream::empty().boxed()),
            Err(_) => VecDeque::new(),
        };
        Ok(lines(logs, first))
    }

    async fn is_running(&self, server: &str) -> Result<bool> {
        Ok(self.find(server, Role::Server).await?.is_some_and(|c| c.running))
    }

    async fn wait(&self, server: &str) -> Result<i64> {
        let found = self.existing(server).await?;
        if found.running { self.exit_code(&found.id).await } else { Ok(found.exit_code) }
    }

    async fn out_of_memory(&self, server: &str) -> Result<bool> { Ok(self.existing(server).await?.out_of_memory) }

    async fn interrupt(&self, server: &str) -> Result<()> { self.signal(server, "INT").await }

    async fn kill(&self, server: &str) -> Result<()> { self.signal(server, "KILL").await }

    async fn remove(&self, server: &str) -> Result<()> {
        let _lock = self.lock(server).await?;
        if let Some(c) = self.find(server, Role::Server).await? { self.delete(&c.id).await?; }
        Ok(())
    }

    /// 100 % entsprechen einem voll ausgelasteten Kern; gemessen wird seit der vorigen Messung.
    async fn usage(&self, server: &str) -> Result<Option<Usage>> {
        let Some(found) = self.find(server, Role::Server).await?.filter(|c| c.running) else { return Ok(None) };
        let last = self.0.cpu.lock().unwrap().get(&found.id).copied();
        let (last_at, last_cpu, last_percent) = match last {
            Some((at, cpu, percent)) => (at, cpu, Some(percent)),
            None => {
                let Some((at, cpu, ..)) = self.sample(&found.id).await? else { return Ok(None) };
                tokio::time::sleep(Duration::from_millis(250)).await;
                (at, cpu, None)
            }
        };
        let Some((at, cpu, memory_bytes, written_bytes)) = self.sample(&found.id).await? else { return Ok(None) };
        let elapsed = at.saturating_duration_since(last_at);
        // Mehrere offene Browser sollen sich die Messung nicht verkürzen
        if let Some(cpu_percent) = last_percent.filter(|_| elapsed < Duration::from_secs(1)) {
            return Ok(Some(Usage { cpu_percent, memory_bytes, written_bytes }));
        }
        let cpu_percent = cpu.saturating_sub(last_cpu) as f64 / elapsed.as_nanos().max(1) as f64 * 100.0;
        self.0.cpu.lock().unwrap().insert(found.id, (at, cpu, cpu_percent));
        Ok(Some(Usage { cpu_percent, memory_bytes, written_bytes }))
    }

    async fn reach(&self, server: &str, port: u16, published: bool) -> Result<Vec<SocketAddr>> {
        let mut all = Vec::new();
        // Bei Docker liegt der Container in einem Netz des Rechners und ist direkt erreichbar, auch ohne Freigabe.
        // Podman mit pasta hat kein solches Netz
        if !self.0.podman && self.find(server, Role::Server).await?.is_some_and(|c| c.running) {
            let c = self.0.client.inspect_container(&self.name(server, Role::Server)?, None).await.map_err(api)?;
            let networks = c.network_settings.and_then(|n| n.networks).unwrap_or_default();
            all.extend(networks.into_values().filter_map(|n| Some(SocketAddr::new(n.ip_address?.parse().ok()?, port))));
        }
        if published { all.push(SocketAddr::from(([127, 0, 0, 1], port))); }
        Ok(all)
    }

    async fn running(&self) -> Result<Vec<String>> {
        Ok(self.list(Role::Server, false).await?.into_iter().map(|(_, server)| server).collect())
    }
}

/// Höchstens 15 Zeichen, mehr erlaubt Linux nicht. Je Panel ein eigener Name
fn bridge(instance: &str) -> String {
    let sum = Sha256::digest(instance);
    format!("{BRIDGE}{:02x}{:02x}{:02x}{:02x}", sum[0], sum[1], sum[2], sum[3])
}
fn bind(path: &std::path::Path, target: &str, what: &str) -> Result<Mount> {
    if !path.is_absolute() || !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        return Err(Error::bad(format!("Der {what} fehlt")));
    }
    let source = path.canonicalize()?.to_str().ok_or_else(|| Error::bad(format!("Der Pfad zum {what} ist kein gültiges UTF-8")))?.to_owned();
    Ok(Mount { typ: Some(MountType::BIND), source: Some(source), target: Some(target.into()), ..Default::default() })
}
fn status(e: &ApiError) -> Option<u16> {
    match e { ApiError::DockerResponseServerError { status_code, .. } => Some(*status_code), _ => None }
}
fn unavailable(text: impl Into<String>) -> Error { Error::User(StatusCode::SERVICE_UNAVAILABLE, text.into()) }
fn api(e: ApiError) -> Error {
    match e {
        ApiError::HyperLegacyError { .. } | ApiError::SocketNotFoundError(_) | ApiError::RequestTimeoutError => {
            tracing::error!("Container-Dienst: {e}");
            unavailable("Docker oder Podman antwortet nicht")
        }
        e => Error::internal(e),
    }
}

type Chunks = BoxStream<'static, std::result::Result<LogOutput, ApiError>>;

/// Macht aus Ausgabestücken Zeilen. Standard- und Fehlerausgabe werden getrennt zusammengesetzt, damit sich
/// angefangene Zeilen nicht vermischen. `first` sind bereits gelesene Stücke.
fn lines(chunks: impl stream::Stream<Item = std::result::Result<LogOutput, ApiError>> + Send + 'static, first: VecDeque<LogOutput>) -> BoxStream<'static, String> {
    let chunks: Chunks = stream::iter(first.into_iter().map(Ok)).chain(chunks).boxed();
    let state = (chunks, [Lines::default(), Lines::default()], VecDeque::new(), false);
    stream::unfold(state, |(mut chunks, mut parts, mut ready, mut end)| async move {
        loop {
            if let Some(line) = ready.pop_front() { return Some((line, (chunks, parts, ready, end))) }
            if end { return None }
            match chunks.next().await {
                Some(Ok(LogOutput::StdErr { message })) => parts[1].push(&message, &mut ready),
                Some(Ok(chunk)) => parts[0].push(&chunk.into_bytes(), &mut ready),
                rest => {
                    if let Some(Err(e)) = rest { tracing::warn!("Ausgabe abgebrochen: {e}"); }
                    end = true;
                    for part in &mut parts { part.finish(&mut ready); }
                }
            }
        }
    }).boxed()
}

#[derive(Default)]
struct Lines { part: Vec<u8>, after_cr: bool }
impl Lines {
    fn push(&mut self, bytes: &[u8], ready: &mut VecDeque<String>) {
        for &b in bytes {
            match b {
                b'\n' if self.after_cr => {}
                b'\n' => self.emit(self.part.len(), ready),
                // Fortschrittsanzeigen überschreiben ihre Zeile mit \r
                b'\r' => {
                    if self.part.is_empty() { self.after_cr = false; continue }
                    self.emit(self.part.len(), ready);
                    self.after_cr = true;
                    continue;
                }
                _ => {
                    self.part.push(b);
                    if self.part.len() >= MAX_LINE { self.emit(self.char_end(), ready); }
                }
            }
            self.after_cr = false;
        }
    }
    fn finish(&mut self, ready: &mut VecDeque<String>) {
        if !self.part.is_empty() { self.emit(self.part.len(), ready); }
    }
    fn emit(&mut self, end: usize, ready: &mut VecDeque<String>) {
        ready.push_back(String::from_utf8_lossy(&self.part[..end]).into_owned());
        self.part.drain(..end);
    }
    /// Ende des letzten vollständigen Zeichens, damit beim Teilen keines zerreißt.
    fn char_end(&self) -> usize {
        let len = self.part.len();
        for back in 1..=3.min(len) {
            let need = match self.part[len - back] { 0xC0..=0xDF => 2, 0xE0..=0xEF => 3, 0xF0..=0xF7 => 4, 0x80..=0xBF => continue, _ => 1 };
            return if need > back { len - back } else { len };
        }
        len
    }
}

#[cfg(test)]
mod tests;
