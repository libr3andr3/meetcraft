// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A person's place in the neighbour network: a name, calls to and from it, and being a neighbour
//! that passes others' calls on.

use meetcraft_mesh::{
    Call, Contacts, Directory, Doors, Identity, Net, Place, Policy, Relay, call, clean_label, full_name, host, place_of, service_ip,
};
use meetcraft_model::{NEIGHBOUR_SCHEME, parse_join_link};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::Duration;

const HELP: &str = "meetcraft-node — meetings through neighbours

FOR A PERSON:
  meetcraft-node host NAME (--anyone | --allow NAME,NAME…) [--no-app]
        be reachable as NAME.yaya.tech: starts your own MeetCraft server and the app on it.
        The name is yours from the first time on; its key stays on this computer.
        --anyone: whoever has the name may call (a meeting still asks for its passcode)
  meetcraft-node join 'yaya://ana.yaya.tech/j/…?pwd=…' [--as NAME] [--expect KEY] [--no-app]
        join someone's meeting. --as: say who you are (needed when they only take some people).
        --expect: go on only if theirs is this key (the letters `lookup` shows)
  meetcraft-node lookup NAME        the key a name has now
  meetcraft-node forget NAME        take the key the name has next (after a new computer)
  meetcraft-node id                 your key

FOR A NEIGHBOUR (a computer others can reach):
  meetcraft-node relay --public ADDRESS:PORT [--bind ADDRESS:PORT]
        pass calls on. Whoever runs the directory lets it in first, by the key it prints.
  meetcraft-node directory --public ADDRESS:PORT [--bind ADDRESS:PORT] [--private-addresses]
        keep the names and the list of neighbours
  meetcraft-node allow KEY [NOTE]   (at the directory) let a neighbour in

EVERYWHERE:
  --directory KEY@ADDRESS:PORT      where the directory is; remembered from then on
  --state FOLDER                    where the key and what is remembered are kept";

struct Stderr;
impl log::Log for Stderr {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, record: &log::Record) {
        eprintln!("[{}] {}", record.level(), record.args());
    }
    fn flush(&self) {}
}
static LOGGER: Stderr = Stderr;

struct Args {
    words: Vec<String>,
    options: Vec<(String, String)>,
    flags: Vec<String>,
}

impl Args {
    fn read() -> Result<Args, String> {
        let (mut words, mut options, mut flags) = (Vec::new(), Vec::new(), Vec::new());
        let mut args = std::env::args().skip(1);
        while let Some(a) = args.next() {
            match a.as_str() {
                "--anyone" | "--no-app" | "--private-addresses" | "--help" | "-h" => flags.push(a),
                "--allow" | "--as" | "--expect" | "--public" | "--bind" | "--directory" | "--state" => {
                    let v = args.next().ok_or_else(|| format!("{a} needs a value (see --help)"))?;
                    options.push((a, v));
                }
                _ if a.starts_with('-') => return Err(format!("don't know `{a}` (see --help)")),
                _ => words.push(a),
            }
        }
        Ok(Args { words, options, flags })
    }
    fn get(&self, name: &str) -> Option<&str> {
        self.options.iter().rev().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }
    fn has(&self, name: &str) -> bool {
        self.flags.iter().any(|f| f == name)
    }
    fn word(&self, i: usize, what: &str) -> Result<&str, String> {
        self.words.get(i).map(String::as_str).ok_or_else(|| format!("{what} is missing (see --help)"))
    }
}

fn state_dir(args: &Args) -> Result<PathBuf, String> {
    let dir = match args.get("--state") {
        Some(d) => PathBuf::from(d),
        None => std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
            .ok_or("Can't tell where to keep things: pass --state")?
            .join("meetcraft/node"),
    };
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    #[cfg(unix)]
    let _ = std::fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700));
    Ok(dir)
}

fn directory_place(args: &Args, state: &Path) -> Result<Place, String> {
    let file = state.join("directory");
    match args.get("--directory") {
        Some(d) => {
            let place = place_of(d)?;
            std::fs::write(&file, format!("{place}\n")).map_err(|e| format!("{}: {e}", file.display()))?;
            Ok(place)
        }
        None => place_of(&std::fs::read_to_string(&file).map_err(|_| "Which directory? Pass --directory KEY@ADDRESS:PORT once.")?),
    }
}

fn socket(s: &str) -> Result<SocketAddr, String> {
    s.parse().map_err(|_| format!("`{s}` is not ADDRESS:PORT, the address a number"))
}

/// A program of ours: beside this one, else wherever the system finds it.
fn program(name: &str) -> Command {
    let beside = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))));
    Command::new(beside.filter(|p| p.is_file()).unwrap_or_else(|| PathBuf::from(name)))
}

fn start(name: &str, args: &[String]) -> Result<Running, String> {
    program(name).args(args).spawn().map(Running).map_err(|e| format!("{name} didn't start: {e}"))
}

/// A program that ends when we do.
struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn main() {
    let _ = log::set_logger(&LOGGER);
    log::set_max_level(log::LevelFilter::Info);
    if let Err(e) = run() {
        eprintln!("meetcraft-node: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args = Args::read()?;
    let command = args.words.first().map(String::as_str).unwrap_or("");
    if command.is_empty() || command == "help" || args.has("--help") || args.has("-h") {
        println!("{HELP}");
        return Ok(());
    }
    let state = state_dir(&args)?;
    let me = Identity::load_or_create(&state.join("identity"))?;
    let contacts = Contacts::open(state.join("contacts"))?;
    let net = || -> Result<Arc<Net>, String> { Ok(Arc::new(Net::new(directory_place(&args, &state)?, Some(state.join("guards"))))) };
    match command {
        "id" => println!("Yours, to read to others: {}\nAs a neighbour: {}", me.fingerprint(), me.noise()),
        "lookup" => {
            let label = clean_label(args.word(1, "The name")?).ok_or("That is not a name.")?;
            let record = net()?.lookup(&label)?;
            println!("{}  {}", full_name(&label), record.fingerprint());
            contacts.check(&record, args.get("--expect"))?;
        }
        "forget" => {
            let label = clean_label(args.word(1, "The name")?).ok_or("That is not a name.")?;
            println!("{}", if contacts.forget(&label)? { "Forgotten." } else { "That name wasn't known." });
        }
        "allow" => {
            let key = args.word(1, "The neighbour's key")?.parse()?;
            Directory::open(&state.join("directory.d"), true)?.allow(&key, &args.words.get(2..).unwrap_or(&[]).join(" "))?;
            println!("Let in. It is handed out within a minute of announcing itself.");
        }
        "relay" | "directory" => return serve(&args, &state, me, command == "directory"),
        "host" => return be_reachable(&args, me, net()?, contacts),
        "join" => return join(&args, &me, net()?.as_ref(), &contacts),
        other => return Err(format!("don't know `{other}` (see --help)")),
    }
    Ok(())
}

fn serve(args: &Args, state: &Path, me: Identity, directory: bool) -> Result<(), String> {
    let public = socket(args.get("--public").ok_or("--public ADDRESS:PORT is needed: where others reach this computer")?)?;
    let everywhere = if public.is_ipv6() { "[::]" } else { "0.0.0.0" };
    let bind = args.get("--bind").map_or_else(|| format!("{everywhere}:{}", public.port()), str::to_string);
    let key = me.noise();
    let relay = Relay {
        me,
        bind,
        public: Some(public),
        directory: if directory { None } else { Some(directory_place(args, state)?) },
        be_directory: if directory { Some(Directory::open(&state.join("directory.d"), args.has("--private-addresses"))?) } else { None },
    };
    let handle = relay.start()?;
    println!("Listening on {}", handle.addr);
    if directory {
        println!("People and neighbours reach this directory with:\n  --directory {}", Place { key, addr: public });
    } else {
        println!("The directory lets this neighbour in with:\n  meetcraft-node allow {key}");
    }
    loop {
        std::thread::park();
    }
}

fn be_reachable(args: &Args, me: Identity, net: Arc<Net>, contacts: Contacts) -> Result<(), String> {
    let label = clean_label(args.word(1, "Your name")?).ok_or("That can't be a name: 3 to 32 letters a-z, digits and hyphens.")?;
    let policy = match (args.has("--anyone"), args.get("--allow")) {
        (true, None) => Policy::Anyone,
        (false, Some(names)) => Policy::Only(names.split(',').map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).collect()),
        _ => return Err("Who may call? Say --anyone, or --allow NAME,NAME".into()),
    };
    let ip = IpAddr::V4(service_ip(&me.id()));
    let server_at = SocketAddr::new(ip, 7400);
    let doors = Doors { signalling: SocketAddr::new(ip, 7402), media: SocketAddr::new(ip, 7401) };
    let name = full_name(&label);
    let options =
        ["--bind", &server_at.to_string(), "--media-port", "7401", "--web-port", "0", "--neighbour-port", "7402", "--neighbour-name", &name];
    let mut server = start("meetcraft-server", &options.map(str::to_string))?;
    println!("Your key, for people to check: {}", me.fingerprint());
    let handle = host(me, net, &label, policy, contacts, doors)?;
    let mut app = None;
    if !args.has("--no-app") {
        std::thread::sleep(Duration::from_millis(500));
        app = Some(start("meetcraft", &["--server".into(), server_at.to_string()])?);
    } else {
        println!("Start meetings with: meetcraft --server {server_at}");
    }
    let (mut said_ready, mut said) = (false, String::new());
    loop {
        if let Ok(Some(status)) = server.0.try_wait() {
            return Err(format!("the meeting server ended ({status})"));
        }
        if let Some(a) = &mut app
            && matches!(a.0.try_wait(), Ok(Some(_)))
        {
            handle.stop();
            return Ok(());
        }
        if handle.ready() && !said_ready {
            println!("People can call {name} now.");
            said_ready = true;
        }
        let trouble = handle.trouble();
        if !handle.ready() && !trouble.is_empty() && trouble != said {
            eprintln!("Not reachable yet: {trouble}");
            said = trouble;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

fn join(args: &Args, me: &Identity, net: &Net, contacts: &Contacts) -> Result<(), String> {
    let link = args.word(1, "The link")?.trim();
    let rest = link.strip_prefix(NEIGHBOUR_SCHEME).ok_or("That is not a link like yaya://ana.yaya.tech/j/…")?;
    let mut join = parse_join_link(&format!("meetcraft://{rest}")).ok_or("That link is not whole.")?;
    let address = match args.get("--expect") {
        Some(print) => format!("{}#{print}", join.server),
        None => join.server.clone(),
    };
    println!("Finding a way to {}…", join.server);
    let on: Call = call(me, args.get("--as"), net, contacts, &address)?;
    println!("Connected, through three neighbours. Their key: {}", on.record.fingerprint());
    join.server = on.signalling.to_string();
    let mut app = None;
    if args.has("--no-app") {
        println!("{}", join.to_url());
    } else {
        app = Some(start("meetcraft", &["--join".into(), join.to_url()])?);
    }
    while !on.over() {
        if let Some(a) = &mut app
            && matches!(a.0.try_wait(), Ok(Some(_)))
        {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err("the call was cut off. Open the link again to come back.".into())
}
