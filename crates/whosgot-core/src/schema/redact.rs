//! Command-line redaction (spec 6.4). On by default everywhere; only the CLI can turn it off.
//!
//! Each word is classified on its own, plus one piece of state carried from the word before:
//! what the previous word says about this one (a secret value, a header value, `user:pass`).

const MASK: &str = "***";

/// Word parts that make a flag, `KEY=` or header name secret. Matched as whole parts, so
/// `--author`, `--tokenizer` and `--keyboard` stay clear.
const SENSITIVE: [&str; 26] = [
    "token",
    "tokens",
    "secret",
    "secrets",
    "password",
    "passwords",
    "passwd",
    "pass",
    "auth",
    "authorization",
    "authentication",
    "credential",
    "credentials",
    "key",
    "keys",
    "apikey",
    "cookie",
    "cookies",
    "session",
    // Compounds written as one part (`--apiKey`, `--accesskey`, `X-AuthToken`).
    "accesskey",
    "secretkey",
    "privatekey",
    "authtoken",
    "accesstoken",
    "clientsecret",
    "sessionid",
];

/// Authentication schemes that precede a credential.
const SCHEMES: [&str; 4] = ["bearer", "basic", "digest", "negotiate"];

/// What the previous word says about the next one.
#[derive(Clone, Copy)]
enum Next {
    Plain,
    /// The value of a secret flag or the credential after a scheme word.
    Secret,
    /// The value of a secret split header: every word until a flag.
    Header,
    /// curl `-u user:pass`.
    UserPass,
    /// The value of `-p`: a password (mysql, sshpass) unless it reads as a port mapping.
    PortOrPass,
}

/// Clients whose attached `-pSECRET` is a password.
const MYSQL: [&str; 9] = [
    "mysql",
    "mariadb",
    "mysqldump",
    "mysqladmin",
    "mysqlimport",
    "mysqlshow",
    "mysqlcheck",
    "mysqlpump",
    "mariadb-dump",
];

/// Programs whose `-p NUMBER` is a port. For any other, a bare number after `-p` is masked
/// (`sshpass -p 482913`). Mappings such as `8080:80` are ports for every program.
const PORT_TOOLS: [&str; 24] = [
    "docker",
    "podman",
    "nerdctl",
    "kubectl",
    "ssh",
    "scp",
    "sftp",
    "rsync",
    "mosh",
    "nc",
    "ncat",
    "netcat",
    "telnet",
    "socat",
    "psql",
    "pg_dump",
    "redis-cli",
    "mongosh",
    "node",
    "npm",
    "npx",
    "pnpm",
    "yarn",
    "bun",
];

/// Prefixes that negate a word: `--detoken`, `--nopassword` name no secret.
const NEGATIONS: [&str; 6] = ["de", "un", "no", "non", "dis", "anti"];

/// Parts that end a one-word compound such as `PGPASSWORD` or `githubtoken`.
const SUFFIXES: [&str; 7] = [
    "password",
    "passwd",
    "secret",
    "token",
    "apikey",
    "credential",
    "credentials",
];

fn sensitive(name: &str) -> bool {
    // camelCase is split too: `refreshToken` -> `refresh`, `token`.
    let mut split = String::with_capacity(name.len() + 4);
    let mut prev_lower = false;
    for c in name.chars() {
        if prev_lower && c.is_ascii_uppercase() {
            split.push('-');
        }
        prev_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        split.push(c.to_ascii_lowercase());
    }
    // `PWD` alone is the working directory; only MySQL's spelling is a password.
    matches!(split.as_str(), "mysql_pwd" | "mysql-pwd")
        || split.split(['-', '_', '.']).any(|p| {
            SENSITIVE.contains(&p)
                || SUFFIXES.iter().any(|s| {
                    p.strip_suffix(s)
                        .is_some_and(|pre| !pre.is_empty() && !NEGATIONS.contains(&pre))
                })
        })
}

fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

fn secret_header(name: &str) -> bool {
    identifier(name) && sensitive(name)
}

/// A word that ends a value: `--anything` or a short flag `-x`. A longer `-word` can be a
/// token, so it does not.
fn is_flag(w: &str) -> bool {
    w.starts_with("--") || (w.len() == 2 && w.starts_with('-'))
}

/// Replaces the secret parts of an argument list with `***`.
pub fn command_line(args: &[String]) -> Vec<String> {
    let mut next = Next::Plain;
    let mysql = args.first().is_some_and(|a0| {
        let base = a0.rsplit(['/', '\\']).next().unwrap_or(a0);
        let base = base.strip_suffix(".exe").unwrap_or(base);
        MYSQL.contains(&base.to_ascii_lowercase().as_str())
    });
    let base = args.first().map_or("", |a0| {
        let b = a0.rsplit(['/', '\\']).next().unwrap_or(a0);
        b.strip_suffix(".exe").unwrap_or(b)
    });
    let base = base.to_ascii_lowercase();
    let port_tool = PORT_TOOLS.contains(&base.as_str())
        || [
            "python",
            "ruby",
            "php",
            "java",
            "deno",
            "next",
            "vite",
            "serve",
            "rails",
            "uvicorn",
            "gunicorn",
            "hypercorn",
            "puma",
            "rackup",
            "bundle",
            "flask",
            "hugo",
            "jekyll",
        ]
        .iter()
        .any(|p| base.starts_with(p));
    args.iter()
        .enumerate()
        .map(|(i, arg)| {
            // mysql's attached form `-pSECRET`.
            if mysql && i > 0 && arg.len() > 2 && arg.starts_with("-p") && !arg.starts_with("--") {
                next = Next::Plain;
                return format!("-p{MASK}");
            }
            let (out, n) = word(arg, next, port_tool);
            next = n;
            out
        })
        .collect()
}

/// Redacts free text such as a process title: split on whitespace, redact as arguments, rejoin.
pub fn text(s: &str) -> String {
    let words: Vec<String> = s.split_whitespace().map(String::from).collect();
    let red = command_line(&words);
    if red == words {
        s.to_string()
    } else {
        red.join(" ")
    }
}

fn word(w: &str, next: Next, port_tool: bool) -> (String, Next) {
    if !is_flag(w) {
        match next {
            Next::Secret if scheme(w) => return (MASK.into(), Next::Secret),
            Next::Secret => return (MASK.into(), Next::Plain),
            Next::Header => return (MASK.into(), Next::Header),
            Next::UserPass => return (user_pass(w), Next::Plain),
            // A port mapping or a path (`mkdir -p ./dir`) is not a password.
            Next::PortOrPass
                if (port_like(w) && (port_tool || !w.chars().all(|c| c.is_ascii_digit())))
                    || w.starts_with(['/', '.', '~']) =>
            {
                return (w.to_string(), Next::Plain);
            }
            Next::PortOrPass => return (MASK.into(), Next::Plain),
            Next::Plain => {}
        }
    }
    let bare = w.trim_start_matches('-');
    if let Some((name, value)) = bare.split_once('=')
        && identifier(name)
    {
        let value = if sensitive(name) {
            MASK.to_string()
        } else if name == "user" {
            user_pass(value)
        } else {
            plain(value)
        };
        return (
            format!("{}={value}", &w[..w.len() - bare.len() + name.len()]),
            Next::Plain,
        );
    }
    // curl's attached form `-ubob:pw`.
    if let Some(rest) = w.strip_prefix("-u")
        && rest.contains(':')
    {
        return (format!("-u{}", user_pass(rest)), Next::Plain);
    }
    if w.starts_with('-') {
        let n = match w {
            "-u" | "--user" => Next::UserPass,
            "-p" => Next::PortOrPass,
            _ if sensitive(bare) => Next::Secret,
            _ => Next::Plain,
        };
        return (w.to_string(), n);
    }
    if w.strip_suffix(':').is_some_and(secret_header) {
        return (w.to_string(), Next::Header);
    }
    if scheme(w) {
        return (MASK.into(), Next::Secret);
    }
    (plain(w), Next::Plain)
}

fn scheme(w: &str) -> bool {
    SCHEMES.iter().any(|s| w.eq_ignore_ascii_case(s))
}

/// `user:pass` or `user:pass@host` keeps the user and host; `host:port` stays as it is.
fn user_pass(v: &str) -> String {
    let Some((user, rest)) = v.split_once(':') else {
        return v.to_string();
    };
    if !rest.contains('@')
        && !rest.is_empty()
        && rest.chars().all(|c| c.is_ascii_digit())
        && (user.contains('.') || user.eq_ignore_ascii_case("localhost"))
    {
        return v.to_string();
    }
    match rest.rsplit_once('@') {
        Some((_, host)) => format!("{user}:{MASK}@{host}"),
        None => format!("{user}:{MASK}"),
    }
}

/// A port or port mapping: `8080`, `8080:80`, `127.0.0.1:8080:80/tcp`, `[::1]:80:80`.
fn port_like(v: &str) -> bool {
    let v = ["/tcp", "/udp", "/sctp"]
        .iter()
        .find_map(|s| v.strip_suffix(s))
        .unwrap_or(v);
    let bracketed = v.contains('[');
    v.chars().any(|c| c.is_ascii_digit())
        && v.chars().all(|c| {
            c.is_ascii_digit()
                || matches!(c, ':' | '.' | '-' | '[' | ']')
                || (bracketed && c.is_ascii_hexdigit())
        })
}

/// A JSON object or array argument with its secret-named keys masked. `None` if it is not JSON.
fn json(v: &str) -> Option<String> {
    let t = v.trim_start();
    if !t.starts_with('{') && !t.starts_with('[') {
        return None;
    }
    let mut doc: serde_json::Value = serde_json::from_str(v).ok()?;
    fn walk(x: &mut serde_json::Value) -> bool {
        match x {
            serde_json::Value::Object(m) => {
                let mut changed = false;
                for (k, val) in m.iter_mut() {
                    if sensitive(k) && !val.is_null() {
                        *val = serde_json::Value::String(MASK.into());
                        changed = true;
                    } else {
                        changed |= walk(val);
                    }
                }
                changed
            }
            serde_json::Value::Array(a) => a.iter_mut().fold(false, |c, x| walk(x) | c),
            _ => false,
        }
    }
    if !walk(&mut doc) {
        return Some(v.to_string());
    }
    // Serializing a Value does not fail; mask the whole word rather than leak if it ever did.
    Some(serde_json::to_string(&doc).unwrap_or_else(|_| MASK.into()))
}

/// A value with no secret name of its own: token shapes, a whole `Name: value` header,
/// free text, URLs.
fn plain(v: &str) -> String {
    if token_shape(v) {
        return MASK.into();
    }
    if let Some(j) = json(v) {
        return j;
    }
    if let Some((name, _)) = v.split_once(':')
        && secret_header(name)
    {
        return format!("{name}: {MASK}");
    }
    if v.contains(char::is_whitespace) {
        return text(v);
    }
    url(v)
}

fn token_shape(v: &str) -> bool {
    let body = |prefix: &str, min: usize| {
        v.strip_prefix(prefix).is_some_and(|r| {
            r.len() >= min
                && r.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        })
    };
    body("sk-", 16)
        || ["ghp_", "gho_", "ghu_", "ghs_", "ghr_"]
            .iter()
            .any(|p| body(p, 20))
        || body("github_pat_", 20)
        || ["xoxb-", "xoxp-", "xoxa-", "xoxr-"]
            .iter()
            .any(|p| body(p, 10))
        || (v.len() == 20
            && v.starts_with("AKIA")
            && v.chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()))
        || jwt(v)
}

fn jwt(v: &str) -> bool {
    let parts: Vec<&str> = v.split('.').collect();
    parts.len() == 3
        && v.starts_with("eyJ")
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        })
}

/// `scheme://user:pass@host` and secret-named query parameters.
fn url(v: &str) -> String {
    let Some(at) = v.find("://") else {
        return v.to_string();
    };
    let (head, rest) = v.split_at(at + 3);
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    let authority = match authority.rsplit_once('@') {
        Some((info, host)) => {
            let user = info.split_once(':').map(|(u, _)| format!("{u}:{MASK}"));
            format!("{}@{host}", user.unwrap_or_else(|| MASK.into()))
        }
        None => authority.to_string(),
    };
    format!("{head}{authority}{}", query(tail))
}

fn query(tail: &str) -> String {
    let Some((path, q)) = tail.split_once('?') else {
        return tail.to_string();
    };
    let q: Vec<String> = q
        .split('&')
        .map(|kv| match kv.split_once('=') {
            Some((k, _)) if sensitive(k) => format!("{k}={MASK}"),
            _ => kv.to_string(),
        })
        .collect();
    format!("{path}?{}", q.join("&"))
}
