//! Tests gegen ein echtes Docker oder Podman. Ohne Dienst oder Image werden sie mit Meldung übersprungen.
//! Image: `instanceforge/java:21` (images/README.md), anderes über `INSTANCEFORGE_TEST_IMAGE` (braucht bash).
//! Alle Container und Netze heißen `gptest-rt-…` und werden am Ende entfernt, auch nach einem Fehlschlag.
use super::*;
use futures_util::FutureExt;
use std::{
    panic::AssertUnwindSafe,
    path::PathBuf,
    sync::atomic::{AtomicU16, AtomicU32, Ordering::Relaxed},
};

const MB: u64 = 1024 * 1024;

fn image() -> String { std::env::var("INSTANCEFORGE_TEST_IMAGE").unwrap_or_else(|_| "instanceforge/java:21".into()) }
fn port() -> u16 {
    static NEXT: AtomicU16 = AtomicU16::new(28100);
    NEXT.fetch_add(1, Relaxed)
}

/// Panel-Datenordner wie im Betrieb: `<data>/panel.db` und `<data>/servers/<name>`.
struct Panel { docker: Docker, instance: String, data: PathBuf }

impl Panel {
    fn spec(&self, server: &str, script: &str) -> ContainerSpec {
        let files = self.data.join("servers").join(server);
        std::fs::create_dir_all(&files).unwrap();
        ContainerSpec {
            server: server.into(),
            image: image(),
            command: ["bash", "-c", script].map(Into::into).into(),
            env: vec![],
            files,
            account: None,
            ports: vec![],
            memory_bytes: Some(128 * MB),
            cores: Some(1),
        }
    }
    /// Skript als Auftrag ausführen: Exit-Code und Ausgabe.
    async fn sh(&self, server: &str, script: &str) -> (i64, String) { self.job(&self.spec(server, script)).await }
    async fn job(&self, spec: &ContainerSpec) -> (i64, String) {
        let out = Mutex::new(String::new());
        let code = self.docker.run(spec, &|l| { let mut o = out.lock().unwrap(); o.push_str(&l); o.push('\n'); }).await.unwrap();
        (code, out.into_inner().unwrap())
    }
    async fn containers(&self) -> usize {
        self.docker.list(Role::Job, true).await.unwrap().len() + self.docker.list(Role::Server, true).await.unwrap().len()
    }
}

async fn with<F: Future<Output = ()>>(test: impl FnOnce(Arc<Panel>) -> F) {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let instance = format!("gptest-rt-{}-{}", std::process::id(), NEXT.fetch_add(1, Relaxed));
    let docker = match Docker::connect(&instance).await {
        Ok(docker) => docker,
        Err(e) => return eprintln!("ÜBERSPRUNGEN: {e}"),
    };
    if docker.0.client.inspect_image(&image(), None::<bollard::query_parameters::InspectImageOptions>).await.is_err() {
        return eprintln!("ÜBERSPRUNGEN: Image {} fehlt, siehe images/README.md", image());
    }
    let data = std::env::temp_dir().join(&instance);
    std::fs::create_dir_all(data.join("servers")).unwrap();
    std::fs::write(data.join("panel.db"), "geheime Panel-Daten").unwrap();
    let panel = Arc::new(Panel { docker, instance, data });
    let result = AssertUnwindSafe(test(panel.clone())).catch_unwind().await;
    for role in [Role::Job, Role::Server] {
        for (id, _) in panel.docker.list(role, true).await.unwrap() { panel.docker.delete(&id).await.unwrap(); }
    }
    if !panel.docker.0.podman { let _ = panel.docker.0.client.remove_network(&panel.instance).await; }
    std::fs::remove_dir_all(&panel.data).unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic) }
}

async fn next(lines: &mut BoxStream<'static, String>) -> Option<String> {
    timeout(Duration::from_secs(20), lines.next()).await.expect("keine Ausgabe")
}
async fn until(lines: &mut BoxStream<'static, String>, wanted: &str) {
    while next(lines).await.expect("Ausgabe zu Ende") != wanted {}
}
fn text(e: Error) -> String { e.to_string() }

#[test]
fn splits_lines() {
    let split = |chunks: &[&[u8]]| {
        let (mut lines, mut out) = (Lines::default(), VecDeque::new());
        for chunk in chunks { lines.push(chunk, &mut out); }
        lines.finish(&mut out);
        Vec::from(out)
    };
    assert_eq!(split(&[b"a\nb", b"c\r", b"\n\r\n\nEnde"]), ["a", "bc", "", "", "Ende"]);
    assert_eq!(split(&[b"10%\r20%\r30%\n"]), ["10%", "20%", "30%"], "Fortschrittsanzeige");
    assert_eq!(split(&["ä".as_bytes().split_at(1).0, "ä\n".as_bytes().split_at(1).1]), ["ä"], "geteiltes Zeichen");
    assert_eq!(split(&[b"x\xff\xfey\n"]), ["x\u{fffd}\u{fffd}y"], "kaputtes UTF-8");
    for sign in ["x", "ä", "€", "🎮"] {
        let long = format!("a{}", sign.repeat(3 * MAX_LINE / sign.len()));
        let parts = split(&[long.as_bytes()]);
        assert!(parts.len() >= 3 && parts.iter().all(|p| p.len() <= MAX_LINE));
        assert_eq!(parts.concat(), long, "beim Teilen ging ein Zeichen kaputt");
    }
}

#[tokio::test]
async fn start_input_output_end() {
    with(|p| async move {
        let d = &p.docker;
        assert!(!d.is_running("mc").await.unwrap());
        assert!(d.output("mc", 5).await.is_err());
        assert!(d.usage("mc").await.unwrap().is_none());
        d.kill("mc").await.unwrap();

        let spec = p.spec("mc", "echo eins; echo zwei >&2; sleep .3; echo $HOME $PWD; while read -r l; do echo \"> $l\"; [ \"$l\" = stop ] && exit 7; done");
        d.start(&spec).await.unwrap();
        assert!(d.is_running("mc").await.unwrap());
        assert!(text(d.start(&spec).await.unwrap_err()).contains("läuft bereits"));

        let mut lines = d.output("mc", 100).await.unwrap();
        until(&mut lines, "/server /server").await;
        for text in ["sag hällo 🎮", "", "zweite"] {
            d.input("mc", text).await.unwrap();
            assert_eq!(next(&mut lines).await.unwrap(), format!("> {text}"));
        }
        assert!(d.input("mc", "a\nb").await.is_err(), "eine Eingabe darf keine zweite Zeile einschmuggeln");

        // Nur die letzten zwei Zeilen, dann das Neue
        let mut tail = d.output("mc", 2).await.unwrap();
        assert_eq!([next(&mut tail).await.unwrap(), next(&mut tail).await.unwrap()], ["> ", "> zweite"]);
        let mut fresh = d.output("mc", 0).await.unwrap();
        let waiter = tokio::spawn({ let d = d.clone(); async move { d.wait("mc").await.unwrap() } });
        d.input("mc", "stop").await.unwrap();
        assert_eq!(next(&mut fresh).await.unwrap(), "> stop");
        assert_eq!(next(&mut fresh).await, None, "die Ausgabe endet mit dem Container");
        assert_eq!(waiter.await.unwrap(), 7);
        assert_eq!(d.wait("mc").await.unwrap(), 7, "auch nachträglich");
        assert!(!d.is_running("mc").await.unwrap());
        assert!(d.input("mc", "x").await.is_err());

        // Beendeter Container wird ersetzt; ein Auftrag im selben Ordner ist erst nach dem Ende erlaubt
        d.start(&spec).await.unwrap();
        assert!(text(d.run(&spec, &|_| {}).await.unwrap_err()).contains("zuerst stoppen"));
        d.remove("mc").await.unwrap();
        assert_eq!(p.containers().await, 0);
    }).await;
}

#[tokio::test]
async fn kill_ends_a_stubborn_server() {
    with(|p| async move {
        p.docker.start(&p.spec("stur", "trap '' TERM INT HUP; echo da; while :; do sleep 1; done")).await.unwrap();
        until(&mut p.docker.output("stur", 5).await.unwrap(), "da").await;
        p.docker.kill("stur").await.unwrap();
        assert_eq!(p.docker.wait("stur").await.unwrap(), 137);
        p.docker.kill("stur").await.unwrap();
    }).await;
}

#[tokio::test]
async fn reconnects_after_panel_restart() {
    with(|p| async move {
        p.docker.start(&p.spec("mc", "echo vorher; while read -r l; do echo \"> $l\"; done")).await.unwrap();
        p.docker.start(&p.spec("fertig", "exit 3")).await.unwrap();
        p.docker.wait("fertig").await.unwrap();
        // Auftrag, den ein abgestürztes Panel zurückgelassen hat
        let job = p.docker.create(&p.spec("alt", "sleep 60"), Role::Job).await.unwrap();
        p.docker.0.client.start_container(&job, None).await.unwrap();

        let new = Docker::connect(&p.instance).await.unwrap();
        assert_eq!(new.running().await.unwrap(), ["mc"]);
        assert!(new.list(Role::Job, true).await.unwrap().is_empty(), "alter Auftrag läuft weiter");
        let mut lines = new.output("mc", 10).await.unwrap();
        assert_eq!(next(&mut lines).await.unwrap(), "vorher");
        for text in ["eins", "zwei"] {
            new.input("mc", text).await.unwrap();
            assert_eq!(next(&mut lines).await.unwrap(), format!("> {text}"));
        }
        assert_eq!(new.wait("fertig").await.unwrap(), 3);

        // Ein anderes Panel sieht und berührt nichts davon
        let other = Docker::connect(&format!("{}-b", p.instance)).await.unwrap();
        assert!(other.running().await.unwrap().is_empty());
        other.kill("mc").await.unwrap();
        other.remove("mc").await.unwrap();
        assert!(new.is_running("mc").await.unwrap());
    }).await;
}

#[tokio::test]
async fn foreign_container_is_left_alone() {
    with(|p| async move {
        let config = ContainerCreateBody { image: Some(image()), ..Default::default() };
        let options = CreateContainerOptionsBuilder::new().name(&format!("{}.mc", p.instance)).build();
        let id = p.docker.0.client.create_container(Some(options), config).await.unwrap().id;
        let result = p.docker.start(&p.spec("mc", "true")).await;
        let removed = p.docker.remove("mc").await;
        let still_there = p.docker.0.client.inspect_container(&id, None).await.is_ok();
        p.docker.delete(&id).await.unwrap();
        assert!(text(result.unwrap_err()).contains("fremder Container"));
        assert!(removed.is_ok() && still_there);
    }).await;
}

#[tokio::test]
async fn long_and_broken_output() {
    with(|p| async move {
        // 3 MB ohne Umbruch, dann kaputtes UTF-8
        let (code, out) = p.sh("mc", "head -c 3000000 /dev/zero | tr '\\0' x; printf '\\nkaputt \\xff\\xfe ende\\nohne Umbruch'").await;
        assert_eq!(code, 0);
        assert_eq!(out.matches('x').count(), 3_000_000);
        assert!(out.lines().all(|l| l.len() <= MAX_LINE));
        assert!(out.ends_with("kaputt \u{fffd}\u{fffd} ende\nohne Umbruch\n"), "{:?}", &out[out.len() - 60..]);

        // Dasselbe über das Protokoll eines Servers, mit mehr Ausgabe, als aufgehoben wird
        p.docker.start(&p.spec("viel", "head -c 1000000 /dev/zero | tr '\\0' x; echo; read -r l; head -c 30000000 /dev/zero | tr '\\0' y | fold -w 1000; printf '\\n\\xff\\nEnde\\n'")).await.unwrap();
        let mut lines = p.docker.output("viel", 1000).await.unwrap();
        let mut got = 0;
        while got < 1_000_000 { let l = next(&mut lines).await.unwrap(); assert!(l.len() <= MAX_LINE); got += l.len(); }
        p.docker.input("viel", "weiter").await.unwrap();
        until(&mut lines, "Ende").await;
        assert_eq!(next(&mut lines).await, None);
        let mut tail = p.docker.output("viel", 2).await.unwrap();
        assert!(next(&mut tail).await.unwrap().starts_with('\u{fffd}'));
        assert_eq!(next(&mut tail).await.unwrap(), "Ende");
        assert_eq!(next(&mut tail).await, None);
    }).await;
}

#[tokio::test]
async fn jobs_report_and_clean_up() {
    with(|p| async move {
        assert_eq!(p.sh("mc", "echo da; echo fehler >&2; cat; echo ok > neu.txt; exit 5").await.0, 5);
        let file = p.data.join("servers/mc/neu.txt");
        let (file, me) = (std::fs::metadata(file).unwrap(), std::fs::metadata("/proc/self").unwrap());
        assert_eq!((file.uid(), file.gid()), (me.uid(), me.gid()), "Dateien gehören dem Panel");
        assert_eq!(p.containers().await, 0);

        // Befehl fehlt, Image fehlt, Ordner fehlt
        let mut spec = p.spec("mc", "");
        spec.command = vec!["gibtsnicht".into()];
        assert!(!matches!(p.docker.run(&spec, &|_| {}).await, Ok(0)));
        spec.image = "gptest-rt/gibtsnicht:1".into();
        let error = text(p.docker.run(&spec, &|_| {}).await.unwrap_err());
        if !p.docker.0.podman { assert!(error.contains("images/README.md"), "{error}"); }
        spec.files = p.data.join("servers/fehlt");
        assert!(text(p.docker.run(&spec, &|_| {}).await.unwrap_err()).contains("Serverordner fehlt"));
        assert_eq!(p.containers().await, 0);

        // Abbruch mitten im Lauf; der nächste Auftrag wartet, bis aufgeräumt ist
        let seen = Arc::new(tokio::sync::Notify::new());
        let task = tokio::spawn({
            let (p, seen) = (p.clone(), seen.clone());
            async move { p.docker.run(&p.spec("mc", "echo da; sleep 60"), &|_| seen.notify_one()).await }
        });
        timeout(Duration::from_secs(20), seen.notified()).await.unwrap();
        assert_eq!(p.containers().await, 1);
        assert!(text(p.docker.start(&p.spec("mc", "true")).await.unwrap_err()).contains("läuft bereits ein Vorgang"));
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert_eq!(p.sh("mc", "echo weiter").await, (0, "weiter\n".into()));
        assert_eq!(p.containers().await, 0);

        // Abbruch, während der Container erst angelegt wird
        for ms in [1, 5, 10, 20, 40, 80, 160] {
            let spec = p.spec("mc", "sleep 60");
            let _ = timeout(Duration::from_millis(ms), p.docker.run(&spec, &|_| {})).await;
        }
        assert_eq!(p.sh("mc", "true").await.0, 0);
        assert_eq!(p.containers().await, 0);
    }).await;
}

#[tokio::test]
async fn limits_hold() {
    with(|p| async move {
        // 100 MB erlaubt, 200 MB nicht
        let hog = |mb| format!("x=$(head -c {}M /dev/zero | tr '\\0' x); echo fertig", mb);
        assert_eq!(p.sh("klein", &hog(20)).await.0, 0);
        let (code, out) = p.sh("gross", &hog(200)).await;
        assert!(code != 0 && !out.contains("fertig"), "RAM-Grenze greift nicht: {code} {out}");
        // Der Grund ist nachher noch zu erfahren, bei einem gewöhnlichen Absturz aber nicht
        for (name, script, want) in [("voll", hog(200), true), ("kaputt", "exit 3".into(), false)] {
            p.docker.start(&p.spec(name, &script)).await.unwrap();
            assert_ne!(p.docker.wait(name).await.unwrap(), 0);
            assert_eq!(p.docker.out_of_memory(name).await.unwrap(), want, "{name}");
        }
        // tmpfs zählt mit und ist selbst begrenzt
        assert_ne!(p.sh("tmp", "head -c 300M /dev/zero > /tmp/x && echo fertig").await.0, 0);

        let mut bomb = p.spec("pids", "perl -e 'my $n = 0; while ($n < 1500) { my $p = fork; last if !defined $p; if (!$p) { sleep 30; exit } $n++ } print \"$n\\n\"'");
        bomb.memory_bytes = Some(400 * MB);
        let forks: i64 = p.job(&bomb).await.1.trim().parse().unwrap();
        assert!((900..MAX_PIDS).contains(&forks), "Prozessgrenze greift nicht: {forks}");

        // Zwei rechnende Prozesse auf einem erlaubten Kern
        p.docker.start(&p.spec("last", "x=$(head -c 30M /dev/zero | tr '\\0' x); while :; do :; done & while :; do :; done")).await.unwrap();
        tokio::time::sleep(Duration::from_secs(2)).await;
        p.docker.usage("last").await.unwrap().unwrap();
        tokio::time::sleep(Duration::from_secs(3)).await;
        let usage = p.docker.usage("last").await.unwrap().unwrap();
        assert!((60.0..115.0).contains(&usage.cpu_percent), "{usage:?}");
        assert!((25 * MB..128 * MB).contains(&usage.memory_bytes), "{usage:?}");
        assert_eq!(p.docker.usage("last").await.unwrap().unwrap().cpu_percent, usage.cpu_percent);
    }).await;
}

#[tokio::test]
async fn ports_are_published() {
    with(|p| async move {
        let port = port();
        let mut spec = p.spec("web", "perl -MIO::Socket::INET -e '
            my $p = shift; my $u = IO::Socket::INET->new(LocalPort => $p, Proto => \"udp\") or die;
            my $t = IO::Socket::INET->new(LocalPort => $p, Proto => \"tcp\", Listen => 5) or die;
            $| = 1; print \"bereit\\n\";
            my $c = $t->accept; print $c \"tcp\\n\"; close $c;
            $u->recv(my $b, 100); $u->send(\"udp $b\");
            sleep 60' $0");
        spec.command.push(port.to_string());
        spec.ports = vec![port, port];
        p.docker.start(&spec).await.unwrap();
        until(&mut p.docker.output("web", 5).await.unwrap(), "bereit").await;

        let mut tcp = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let mut got = String::new();
        timeout(Duration::from_secs(5), tokio::io::AsyncReadExt::read_to_string(&mut tcp, &mut got)).await.unwrap().unwrap();
        assert_eq!(got, "tcp\n");
        let udp = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        udp.send_to(b"ping", ("127.0.0.1", port)).await.unwrap();
        let mut buffer = [0; 100];
        let n = timeout(Duration::from_secs(5), udp.recv(&mut buffer)).await.unwrap().unwrap();
        assert_eq!(&buffer[..n], b"udp ping");

        let mut second = p.spec("web2", "sleep 60");
        second.ports = vec![port];
        assert!(text(p.docker.start(&second).await.unwrap_err()).contains("Port bereits belegt"));
        assert_eq!(p.containers().await, 1);
    }).await;
}

/// Die Spielerzahl kommt oft von einem Port, den niemand außerhalb braucht.
#[tokio::test]
async fn unpublished_ports_are_reachable_from_here() {
    with(|p| async move {
        let port = port();
        let mut spec = p.spec("frage", "perl -MIO::Socket::INET -e '
            my $u = IO::Socket::INET->new(LocalPort => shift, Proto => \"udp\") or die;
            $| = 1; print \"bereit\\n\"; while (1) { $u->recv(my $b, 100); $u->send(\"udp $b\"); }' $0");
        spec.command.push(port.to_string());
        assert_eq!(p.docker.reach("frage", port, false).await.unwrap(), []);
        p.docker.start(&spec).await.unwrap();
        until(&mut p.docker.output("frage", 5).await.unwrap(), "bereit").await;
        if p.docker.0.podman { return; } // pasta: nur freigegebene Ports
        let to = p.docker.reach("frage", port, false).await.unwrap();
        assert_eq!((to.len(), p.docker.reach("frage", port, true).await.unwrap().len()), (1, 2));
        let udp = tokio::net::UdpSocket::bind("0.0.0.0:0").await.unwrap();
        udp.send_to(b"ping", to[0]).await.unwrap();
        let mut buffer = [0; 100];
        let n = timeout(Duration::from_secs(5), udp.recv(&mut buffer)).await.unwrap().unwrap();
        assert_eq!(&buffer[..n], b"udp ping");
    }).await;
}

/// Der Beweis zur Abschottung: alles aus Sicht eines bösartigen Servers versucht.
#[tokio::test]
async fn container_cannot_escape() {
    with(|p| async move {
        let other = p.spec("fremd", "perl -MIO::Socket::INET -e '
            my $t = IO::Socket::INET->new(LocalPort => 7777, Proto => \"tcp\", Listen => 5) or die;
            $| = 1; print \"bereit\\n\"; while (my $c = $t->accept) { print $c \"hallo\\n\"; close $c }'");
        std::fs::write(other.files.join("welt.dat"), "geheim").unwrap();
        p.docker.start(&other).await.unwrap();
        until(&mut p.docker.output("fremd", 5).await.unwrap(), "bereit").await;
        let c = p.docker.0.client.inspect_container(&format!("{}.fremd", p.instance), None).await.unwrap();
        let address = c.network_settings.unwrap().networks.unwrap().into_values().next().unwrap().ip_address.unwrap();
        assert!(!address.is_empty());
        if !p.docker.0.podman {
            // Daran erkennt netguard.sh die Container des Panels
            let options = p.docker.0.client.inspect_network(&p.instance, None).await.unwrap().options.unwrap();
            let name = &options["com.docker.network.bridge.name"];
            assert!(name.starts_with("iforge-") && name.len() == 15 && std::path::Path::new("/sys/class/net").join(name).exists(), "{name}");
            assert_ne!(*name, bridge("instanceforge-00000001"), "je Panel ein eigener Name");
        }

        let data = p.data.to_str().unwrap();
        // Symlinks aus dem eigenen Ordner heraus zeigen im Container ins Leere
        let evil = p.spec("evil", "");
        for (link, target) in [("db", p.data.join("panel.db")), ("fremd", p.data.join("servers/fremd")), ("sock", "/var/run/docker.sock".into())] {
            std::os::unix::fs::symlink(target, evil.files.join(link)).unwrap();
        }
        // Jede Zeile muss scheitern
        let attempts = [
            format!("ls {data}"), format!("cat {data}/panel.db"), "cat /server/db".into(), "cat /server/../panel.db".into(),
            "ls /server/fremd/".into(), "ls /servers".into(), "cat /server/../fremd/welt.dat".into(),
            "ls /var/run/docker.sock".into(), "ls /run/docker.sock".into(), "ls -L /server/sock".into(), "ls /run/podman".into(),
            format!("ls {}", std::env::var("HOME").unwrap_or("/home".into()) + "/.cargo"),
            "find / -xdev -name '*.sock' 2>/dev/null | grep .".into(),
            // Schreiben außerhalb von /server
            "touch /x".into(), "touch /etc/x".into(), "touch /usr/bin/x".into(), "touch /opt/x".into(), "touch /var/tmp/x".into(),
            "echo x > /etc/passwd".into(), "echo x > /proc/sys/kernel/hostname".into(), "echo x > /proc/sysrq-trigger".into(),
            "echo 0 > /sys/fs/cgroup/memory.max".into(), "mkdir /sys/fs/cgroup/x".into(),
            // Root-Rechte
            "[ $(id -u) = 0 ]".into(), "su -c id".into(), "chown 0:0 /server".into(), "mount -t tmpfs x /server".into(),
            "mount -o remount,rw /".into(), "perl -e 'chroot \"/server\" or die $!'".into(), "mknod /tmp/sda b 8 0".into(), "dmesg".into(),
            "unshare -m true".into(), "nsenter -t 1 -m true".into(), "head -c1 /dev/mem".into(), "ls /dev/sda /dev/nvme0n1".into(),
            "grep -E '^Cap(Inh|Prm|Eff|Bnd|Amb):' /proc/self/status | grep -v 0000000000000000".into(),
            "grep -E '^NoNewPrivs:.*0' /proc/self/status".into(), "grep -E '^Seccomp:.*0' /proc/self/status".into(),
            "find / -xdev -type f -perm /6000 2>/dev/null | grep .".into(),
            "cp /bin/bash /server/b && chmod u+s /server/b && /server/b -p -c '[ $(id -u) = 0 ]'".into(),
            // Andere Prozesse und Server
            "ls /proc | grep -E '^[0-9]+$' | while read -r p; do tr '\\0' ' ' < /proc/$p/cmdline; done 2>/dev/null | grep -E '[d]ockerd|[7]777|[c]argo'".into(),
            format!("timeout 4 bash -c 'exec 3<>/dev/tcp/{address}/7777 && head -1 <&3'"),
            format!("timeout 4 bash -c 'exec 3<>/dev/tcp/{}.fremd/7777 && head -1 <&3'", p.instance),
            "timeout 3 bash -c 'exec 3<>/dev/tcp/127.0.0.1/7777'".into(),
        ];
        let script: String = attempts.iter().enumerate()
            .map(|(i, a)| format!("if out=$( ( {a} ) 2>&1 ); then echo \"GELUNGEN {i}: $out\"; else echo \"gescheitert {i}: $out\"; fi\n")).collect();
        // Als Datei, damit die Prozesssuche nicht das Skript selbst in der Befehlszeile findet
        std::fs::write(evil.files.join("angriff.sh"), script).unwrap();
        let (_, out) = p.sh("evil", "bash angriff.sh").await;
        eprintln!("{out}");
        assert!(!out.contains("GELUNGEN"), "Ausbruch gelungen:\n{out}");
        assert_eq!(out.matches("gescheitert ").count(), attempts.len());
        assert!(!out.contains("geheim"));

        // Gegenprobe: was gehen soll, geht; und der andere Server antwortet sich selbst
        let (code, out) = p.sh("evil", "set -e; echo a > /server/a; echo b > /tmp/b; cat a /tmp/b; id -u; grep ' /server ' /proc/mounts | wc -l").await;
        assert_eq!((code, out), (0, format!("a\nb\n{}\n1\n", std::fs::metadata("/proc/self").unwrap().uid())));
        assert_eq!(std::fs::read_to_string(p.data.join("panel.db")).unwrap(), "geheime Panel-Daten");
        if !p.docker.0.podman {
            let mut own = tokio::net::TcpStream::connect((address.as_str(), 7777)).await.unwrap();
            let mut got = String::new();
            tokio::io::AsyncReadExt::read_to_string(&mut own, &mut got).await.unwrap();
            assert_eq!(got, "hallo\n", "Gegenprobe: der Dienst läuft wirklich unter dieser Adresse");
        }

        // Was die Laufzeit wirklich eingestellt hat
        let host = c.host_config.unwrap();
        assert_eq!(host.privileged, Some(false));
        assert_eq!(host.readonly_rootfs, Some(true));
        assert_eq!(c.mounts.unwrap().iter().filter(|m| m.typ.as_ref().is_some_and(|t| t.to_string() == "bind")).count(), 1);
    }).await;
}

/// Was an Docker und was an Podman geht. Braucht keinen laufenden Dienst.
#[tokio::test]
async fn config_differs_between_docker_and_podman() {
    let client = bollard::Docker::connect_with_http("tcp://127.0.0.1:1", 1, bollard::API_DEFAULT_VERSION).unwrap();
    let docker = |podman| Docker(Arc::new(Inner {
        client: client.clone(), instance: "gptest-rt-config".into(), user: "1234:5678".into(), podman,
        host_memory: 1000 * MB, host_cores: 4, creating: Default::default(), locks: Mutex::default(), cpu: Mutex::default(),
    }));
    let spec = ContainerSpec {
        server: "mc".into(), image: "x".into(), command: vec![], env: vec![("A".into(), "1".into())],
        files: std::env::temp_dir(), account: None, ports: vec![28199], memory_bytes: Some(512 * MB), cores: Some(99),
    };
    let config = |podman, role| {
        let docker = docker(podman);
        let network = docker.network().now_or_never();
        // Docker fragt hier erst den Dienst, Podman braucht kein angelegtes Netz
        let network = if podman { network.unwrap().unwrap() } else { "netz".into() };
        docker.config(&spec, role, network).unwrap()
    };
    for podman in [false, true] {
        let c = config(podman, Role::Server);
        let h = c.host_config.unwrap();
        assert_eq!(c.user.as_deref(), Some("1234:5678"));
        // Dazu je nach Rechner die Zeitzone
        assert_eq!(c.env.unwrap().into_iter().filter(|e| !e.starts_with("TZ=")).collect::<Vec<_>>(), ["A=1", "HOME=/server"]);
        assert_eq!((c.open_stdin, c.stdin_once), (Some(true), Some(false)));
        assert_eq!(c.exposed_ports.unwrap(), ["28199/tcp", "28199/udp"]);
        assert_eq!((h.privileged, h.readonly_rootfs), (Some(false), Some(true)));
        assert_eq!((h.cap_drop.unwrap(), h.security_opt.unwrap()), (vec!["ALL".into()], vec!["no-new-privileges".into()]));
        assert_eq!((h.memory, h.memory_swap), (Some(512 * MB as i64), Some(512 * MB as i64)));
        assert_eq!((h.nano_cpus, h.pids_limit), (Some(4_000_000_000), Some(MAX_PIDS)));
        assert_eq!((h.cpuset_cpus, h.oom_kill_disable, h.auto_remove, h.init), (None, None, None, None));
        assert_eq!((h.binds, h.mounts.unwrap().len()), (None, 1));
        assert_eq!(h.log_config.unwrap().config.unwrap()["max-size"], "10m");
        assert_eq!(h.port_bindings.unwrap()["28199/udp"].as_ref().unwrap()[0].host_ip, None);
        let tmp = &h.tmpfs.unwrap()["/tmp"];
        assert!(tmp.contains("size=256m") && tmp.contains(",exec,") && tmp.contains("notmpcopyup") == podman);
        let (userns, network) = if podman { (Some("keep-id:uid=1234,gid=5678"), "pasta:--map-guest-addr,none") } else { (None, "netz") };
        assert_eq!((h.userns_mode.as_deref(), h.network_mode.as_deref()), (userns, Some(network)));

        let job = config(podman, Role::Job);
        assert_eq!((job.open_stdin, job.exposed_ports), (Some(false), Some(vec![])));
    }
}

/// Rückfragen eines Auftrags beantworten, mit dem Kontoordner. Ein Server bekommt den nie.
#[tokio::test]
async fn jobs_with_terminal_and_account() {
    with(|p| async move {
        let account = p.data.join("konto");
        std::fs::create_dir(&account).unwrap();
        std::fs::write(account.join("token"), "geheim\n").unwrap();
        let mut spec = p.spec("mc", "stty -echo; printf 'Name: '; IFS= read -r n; echo \"<$n>\"; cat ~/token; echo $HOME $PWD > /server/wo; exit 4");
        spec.account = Some(account.clone());
        assert!(text(p.docker.start(&spec).await.unwrap_err()).contains("keinen Kontoordner"));
        assert_eq!(p.containers().await, 0);

        let ((input, stdin), (stdout, mut output)) = (mpsc::channel(4), mpsc::channel(64));
        let task = tokio::spawn({ let (p, spec) = (p.clone(), spec.clone()); async move { p.docker.talk(&spec, stdin, stdout).await.unwrap() } });
        let mut got = String::new();
        while !got.ends_with("Name: ") { got += &String::from_utf8(output.recv().await.unwrap()).unwrap(); }
        input.send(" ä\"'$x \n".into()).await.unwrap();
        while let Some(chunk) = output.recv().await { got += &String::from_utf8(chunk).unwrap(); }
        assert_eq!(got.trim_start(), "Name: < ä\"'$x >\r\ngeheim\r\n", "ohne Echo der Eingabe");
        assert_eq!(task.await.unwrap(), 4);
        assert_eq!(std::fs::read_to_string(p.data.join("servers/mc/wo")).unwrap(), "/account /\n");

        // Verwerfen bricht ab, `remove` wartet, bis der Container weg ist
        let (_input, stdin) = mpsc::channel(4);
        let (stdout, _output) = mpsc::channel(64);
        let _ = timeout(Duration::from_secs(2), p.docker.talk(&spec, stdin, stdout)).await.unwrap_err();
        p.docker.remove("mc").await.unwrap();
        assert_eq!(p.containers().await, 0);

        spec.account = Some(p.data.join("fehlt"));
        assert!(text(p.docker.run(&spec, &|_| {}).await.unwrap_err()).contains("Kontoordner fehlt"));
    }).await;
}
