//! Test helper: opens one listener on an ephemeral port and prints the port on stdout (spec 10.6).
//!
//! Flags: `--proto tcp|udp`, `--bind ADDR`, `--cwd DIR`, `--ignore-term`, `--fork-holder`,
//! `--chain N` (N launcher processes above the listener), `--respawn` (a parent restarts the
//! listener on the same port when it dies), `--port N` (used internally by `--respawn`).

use std::io::{BufRead, BufReader, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, UdpSocket};
use std::process::{Command, Stdio};
use std::time::Duration;

#[derive(Clone)]
struct Opts {
    udp: bool,
    bind: IpAddr,
    cwd: Option<String>,
    ignore_term: bool,
    fork_holder: bool,
    chain: u32,
    respawn: bool,
    port: u16,
}

fn parse() -> Result<Opts, String> {
    let mut o = Opts {
        udp: false,
        bind: IpAddr::from([127, 0, 0, 1]),
        cwd: None,
        ignore_term: false,
        fork_holder: false,
        chain: 0,
        respawn: false,
        port: 0,
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut val = |n: &str| it.next().ok_or(format!("{n} needs a value"));
        match a.as_str() {
            "--proto" => o.udp = val("--proto")? == "udp",
            "--bind" => o.bind = val("--bind")?.parse().map_err(|e| format!("--bind: {e}"))?,
            "--cwd" => o.cwd = Some(val("--cwd")?),
            "--ignore-term" => o.ignore_term = true,
            "--fork-holder" => o.fork_holder = true,
            "--respawn" => o.respawn = true,
            "--chain" => {
                o.chain = val("--chain")?
                    .parse()
                    .map_err(|e| format!("--chain: {e}"))?
            }
            "--port" => o.port = val("--port")?.parse().map_err(|e| format!("--port: {e}"))?,
            other => return Err(format!("unknown flag {other}")),
        }
    }
    Ok(o)
}

impl Opts {
    /// The flags to pass to a child, with chain and respawn adjusted.
    fn child_args(&self, chain: u32, respawn: bool, port: u16) -> Vec<String> {
        let mut v = vec![
            "--proto".into(),
            if self.udp { "udp" } else { "tcp" }.into(),
            "--bind".into(),
            self.bind.to_string(),
            "--chain".into(),
            chain.to_string(),
            "--port".into(),
            port.to_string(),
        ];
        if let Some(c) = &self.cwd {
            v.extend(["--cwd".into(), c.clone()]);
        }
        if self.ignore_term {
            v.push("--ignore-term".into());
        }
        if self.fork_holder {
            v.push("--fork-holder".into());
        }
        if respawn {
            v.push("--respawn".into());
        }
        v
    }
}

fn main() {
    if let Err(e) = run() {
        eprintln!("devports-testbed: {e}");
        std::process::exit(2);
    }
}

fn run() -> Result<(), String> {
    let o = parse()?;
    if let Some(c) = &o.cwd {
        std::env::set_current_dir(c).map_err(|e| format!("--cwd: {e}"))?;
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    if o.chain > 0 {
        let st = Command::new(&exe)
            .args(o.child_args(o.chain - 1, o.respawn, o.port))
            .status()
            .map_err(|e| e.to_string())?;
        std::process::exit(st.code().unwrap_or(1));
    }
    if o.respawn {
        return respawn(&o, &exe);
    }
    serve(&o)
}

fn respawn(o: &Opts, exe: &std::path::Path) -> Result<(), String> {
    let mut port = o.port;
    loop {
        let mut child = Command::new(exe)
            .args(o.child_args(0, false, port))
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let out = child.stdout.take().ok_or("no stdout")?;
        let mut line = String::new();
        BufReader::new(out)
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        port = line.trim().parse().unwrap_or(port);
        // The reader may be gone after the first line; the port line is then not needed.
        let _ = write!(std::io::stdout(), "{line}");
        let _ = std::io::stdout().flush();
        let _ = child.wait();
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn serve(o: &Opts) -> Result<(), String> {
    let addr = SocketAddr::new(o.bind, o.port);
    enum L {
        Tcp(TcpListener),
        Udp(UdpSocket),
    }
    let (l, port) = if o.udp {
        let s = UdpSocket::bind(addr).map_err(|e| e.to_string())?;
        let p = s.local_addr().map_err(|e| e.to_string())?.port();
        (L::Udp(s), p)
    } else {
        let s = TcpListener::bind(addr).map_err(|e| e.to_string())?;
        let p = s.local_addr().map_err(|e| e.to_string())?.port();
        (L::Tcp(s), p)
    };
    #[cfg(unix)]
    {
        if o.ignore_term {
            // SAFETY: signal() with SIG_IGN installs no handler code, so there is nothing to race.
            unsafe { libc::signal(libc::SIGTERM, libc::SIG_IGN) };
        }
        if o.fork_holder {
            // SAFETY: the process is single threaded here; the child only sleeps.
            let pid = unsafe { libc::fork() };
            if pid == 0 {
                loop {
                    std::thread::sleep(Duration::from_secs(3600));
                }
            }
        }
    }
    let _ = writeln!(std::io::stdout(), "{port}");
    let _ = std::io::stdout().flush();
    match l {
        L::Tcp(t) => {
            let mut keep = Vec::new();
            for s in t.incoming().flatten() {
                keep.push(s);
            }
        }
        L::Udp(u) => {
            let mut buf = [0u8; 64];
            while u.recv_from(&mut buf).is_ok() {}
        }
    }
    Ok(())
}
