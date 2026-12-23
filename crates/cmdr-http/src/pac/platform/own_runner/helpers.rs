//! The functions a PAC may call: the original Netscape set every browser has, with browsers'
//! answers. A call none of them can read throws, so the run fails ❌ rather than taking a branch
//! the PAC's author didn't write.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::Instant;

use sandbolt::{Args, Handle, JsResult, Scope, ValueType};

use super::calendar::{self, Part};
use super::surroundings::Surroundings;
use super::{Failure, MAX_LOOKUPS};

/// The longest text a helper takes: a host name is at most 253 bytes, and a URL here has no path.
/// It bounds `shExpMatch`, whose work the engine's own limits don't see.
const MAX_TEXT: usize = 4096;

/// What the helpers of one run share.
pub(super) struct Helpers {
    surroundings: Arc<dyn Surroundings>,
    now: jiff::ZonedDateTime,
    deadline: Instant,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The names looked up so far, each once a run.
    lookups: HashMap<String, Option<Ipv4Addr>>,
    /// Why the run can't be trusted any more, whatever the script makes of the error it got.
    failure: Option<Failure>,
}

impl Helpers {
    pub(super) fn new(surroundings: Arc<dyn Surroundings>, now: jiff::ZonedDateTime, deadline: Instant) -> Self {
        Self {
            surroundings,
            now,
            deadline,
            state: Mutex::default(),
        }
    }

    /// Why the run failed in a helper, if it did.
    pub(super) fn failure(&self) -> Option<Failure> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).failure
    }

    /// `host`'s first IPv4 address (these helpers predate IPv6), or `None` when it has none.
    fn resolve(&self, host: &str) -> Result<Option<Ipv4Addr>, Failure> {
        if let Ok(address) = host.parse::<IpAddr>() {
            return Ok(match address {
                IpAddr::V4(address) => Some(address),
                IpAddr::V6(_) => None,
            });
        }
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(failure) = state.failure {
            return Err(failure);
        }
        if let Some(known) = state.lookups.get(host) {
            return Ok(*known);
        }
        let found = if state.lookups.len() >= MAX_LOOKUPS {
            Err(Failure::TooManyLookups)
        } else {
            self.look_up(host)
        };
        match found {
            Ok(address) => {
                state.lookups.insert(host.to_string(), address);
            }
            Err(failure) => state.failure = Some(failure),
        }
        found
    }

    /// One lookup, on a thread of its own: the OS's resolver can't be cancelled, and can take far
    /// longer than a run has. A thread left waiting on it ends when the resolver gives up.
    fn look_up(&self, host: &str) -> Result<Option<Ipv4Addr>, Failure> {
        let (sender, receiver) = mpsc::channel();
        let (surroundings, name) = (self.surroundings.clone(), host.to_string());
        std::thread::Builder::new()
            .name(String::from("cmdr-http-pac-dns"))
            .spawn(move || {
                // The run may have given up already; nothing else to tell.
                let _ = sender.send(surroundings.lookup(&name));
            })
            .map_err(|_| Failure::Broken)?;
        let left = self.deadline.saturating_duration_since(Instant::now());
        let addresses = receiver.recv_timeout(left).map_err(|_| Failure::TooSlow)?;
        Ok(addresses.into_iter().find_map(|address| match address {
            IpAddr::V4(address) => Some(address),
            IpAddr::V6(_) => None,
        }))
    }
}

/// Defines every helper as a global.
pub(super) fn define(scope: &mut Scope<'_>, helpers: &Arc<Helpers>) -> JsResult<()> {
    function(scope, "isPlainHostName", 1, |scope, args| {
        let host = text(scope, args, 0)?;
        scope.boolean(!host.contains(['.', ':']))
    })?;
    function(scope, "dnsDomainIs", 2, |scope, args| {
        let (host, domain) = (text(scope, args, 0)?, text(scope, args, 1)?);
        scope.boolean(host.ends_with(&domain))
    })?;
    function(scope, "localHostOrDomainIs", 2, |scope, args| {
        let (host, full) = (text(scope, args, 0)?, text(scope, args, 1)?);
        let short = full.strip_prefix(&host).is_some_and(|rest| rest.starts_with('.'));
        scope.boolean(host == full || short)
    })?;
    function(scope, "dnsDomainLevels", 1, |scope, args| {
        let host = text(scope, args, 0)?;
        // At most `MAX_TEXT` dots, so exact as a number.
        let dots = u32::try_from(host.matches('.').count()).unwrap_or(u32::MAX);
        scope.number(f64::from(dots))
    })?;
    function(scope, "shExpMatch", 2, |scope, args| {
        let (candidate, pattern) = (text(scope, args, 0)?, text(scope, args, 1)?);
        scope.boolean(shell_match(candidate.as_bytes(), pattern.as_bytes()))
    })?;
    // Some PACs keep a debugging `alert` in, which browsers log or show. It has no reader here.
    function(scope, "alert", 1, |scope, _| scope.undefined())?;

    let known = helpers.clone();
    function(scope, "myIpAddress", 0, move |scope, _| {
        let address = known.surroundings.own_address();
        scope.new_string(&address.to_string())
    })?;
    let known = helpers.clone();
    function(scope, "dnsResolve", 1, move |scope, args| {
        match resolved(scope, args, &known)? {
            Some(address) => scope.new_string(&address.to_string()),
            None => scope.null(),
        }
    })?;
    let known = helpers.clone();
    function(scope, "isResolvable", 1, move |scope, args| {
        let found = resolved(scope, args, &known)?.is_some();
        scope.boolean(found)
    })?;
    let known = helpers.clone();
    function(scope, "isInNet", 3, move |scope, args| {
        let (network, mask) = (text(scope, args, 1)?, text(scope, args, 2)?);
        let (Ok(network), Ok(mask)) = (network.parse::<Ipv4Addr>(), mask.parse::<Ipv4Addr>()) else {
            return Err(scope.throw_type_error("isInNet needs an IPv4 network and mask"));
        };
        let address = resolved(scope, args, &known)?;
        scope.boolean(
            address.is_some_and(|address| address.to_bits() & mask.to_bits() == network.to_bits() & mask.to_bits()),
        )
    })?;

    for (name, rule) in [
        ("weekdayRange", calendar::weekday_range as calendar::Rule),
        ("dateRange", calendar::date_range),
        ("timeRange", calendar::time_range),
    ] {
        let known = helpers.clone();
        function(scope, name, 1, move |scope, args| {
            let parts = parts(scope, args)?;
            match calendar::judge(rule, &parts, &known.now) {
                Some(holds) => scope.boolean(holds),
                None => Err(scope.throw_type_error("a date or time rule Cmdr can't read")),
            }
        })?;
    }
    Ok(())
}

/// Defines one global function.
fn function(
    scope: &mut Scope<'_>,
    name: &str,
    length: u32,
    run: impl for<'a> Fn(&mut Scope<'a>, Args<'a>) -> JsResult<Handle<'a>> + Send + Sync + 'static,
) -> JsResult<()> {
    let function = scope.new_raw_function(name, length, move |scope, call| run(scope, call.args))?;
    scope.define_global(name, function)
}

/// Argument `index` as text, the way JavaScript would make it one. A missing or `null` one throws.
fn text<'s>(scope: &mut Scope<'s>, args: Args<'s>, index: usize) -> JsResult<String> {
    let given = args
        .get(index)
        .filter(|value| !matches!(scope.type_of(*value), ValueType::Undefined | ValueType::Null));
    let Some(value) = given else {
        return Err(scope.throw_type_error("a missing argument"));
    };
    let text = scope.to_string(value)?;
    if text.len() > MAX_TEXT {
        return Err(scope.throw_range_error("an argument too long to be a host or a pattern"));
    }
    Ok(text)
}

/// The first argument's IPv4 address, or `None` when it has none.
fn resolved<'s>(scope: &mut Scope<'s>, args: Args<'s>, helpers: &Helpers) -> JsResult<Option<Ipv4Addr>> {
    let host = text(scope, args, 0)?;
    helpers
        .resolve(&host)
        .map_err(|_| scope.throw_error("the lookup didn't finish"))
}

/// The arguments of a date or time helper.
fn parts<'s>(scope: &mut Scope<'s>, args: Args<'s>) -> JsResult<Vec<Part>> {
    if args.len() > calendar::MAX_PARTS {
        return Err(scope.throw_type_error("too many arguments"));
    }
    (0..args.len())
        .map(|index| text(scope, args, index).map(|text| Part::read(&text)))
        .collect()
}

/// Whether the whole of `text` matches `pattern`, where `*` is any run of characters and `?` any
/// one. Backtracks to the last `*` only, so it takes at most `text` × `pattern` steps.
fn shell_match(text: &[u8], pattern: &[u8]) -> bool {
    let (mut at, mut next) = (0, 0);
    let mut last_star: Option<(usize, usize)> = None;
    while at < text.len() {
        match pattern.get(next) {
            Some(b'*') => {
                last_star = Some((next, at));
                next += 1;
            }
            Some(b'?') => {
                at += 1;
                next += 1;
            }
            Some(byte) if *byte == text[at] => {
                at += 1;
                next += 1;
            }
            _ => match last_star {
                Some((star, from)) => {
                    last_star = Some((star, from + 1));
                    at = from + 1;
                    next = star + 1;
                }
                None => return false,
            },
        }
    }
    pattern[next..].iter().all(|byte| *byte == b'*')
}
