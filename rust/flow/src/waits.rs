//! Steps that wait (ADR-079): `flow.sleep` (for a while, or until a time) and `flow.wait_event` (for an event about
//! the resource, or any event of a name, with a time limit). Both hold their item with a `pending` answer, so a wait
//! takes no lane and no try, survives a restart (the deadline is in the item's checkpoint) and shows on the run's
//! page as waiting; the engine wakes a `flow.wait_event` item the moment its event comes (`Runner::send_event`).

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::control::{EventMatch, parse_duration};
use crate::error::StepError;
use crate::step::{Class, Inputs, Role, Step, StepCtx, StepOutputs, StepSpec};
use crate::types::{Port, PortType};

/// The step that sleeps.
pub const SLEEP: &str = "flow.sleep";
/// The step that waits for an event.
pub const WAIT_EVENT: &str = "flow.wait_event";
/// The longest a wait looks away before it checks its deadline again (an event wakes it at once).
const LOOK_AGAIN_S: f64 = 3600.0;
/// A wait's time limit when none is given.
pub const DEFAULT_TIMEOUT: &str = "7d";

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn params_error(m: impl Into<String>) -> StepError {
    StepError::permanent(m).with_kind("params")
}

/// When an ISO 8601 / RFC 3339 time (`2026-12-08T09:00:00Z`) or seconds since 1970 is.
fn when_of(v: &Value) -> Result<f64, String> {
    match v {
        Value::Number(n) => n.as_f64().ok_or_else(|| "not a time".to_string()),
        Value::String(s) => {
            if let Ok(n) = s.trim().parse::<f64>() {
                return Ok(n);
            }
            parse_rfc3339(s.trim())
                .ok_or_else(|| format!("`{s}` isn't a time (2026-12-08T09:00:00Z)"))
        }
        _ => Err("not a time".to_string()),
    }
}

/// Days since 1970-01-01 of a civil date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `2026-12-08T09:00:00Z`, `2026-12-08T09:00:00.5+05:00`, `2026-12-08` as seconds since 1970.
pub fn parse_rfc3339(s: &str) -> Option<f64> {
    let num = |t: &str| t.parse::<i64>().ok();
    let (date, time) = match s.split_once(['T', 't', ' ']) {
        Some((d, t)) => (d, Some(t)),
        None => (s, None),
    };
    let mut d = date.split('-');
    let (y, mo, da) = (num(d.next()?)?, num(d.next()?)?, num(d.next()?)?);
    if d.next().is_some() || !(1..=12).contains(&mo) || !(1..=31).contains(&da) {
        return None;
    }
    let mut secs = days_from_civil(y, mo, da) as f64 * 86_400.0;
    if let Some(t) = time {
        let (clock, offset) = if let Some(c) = t.strip_suffix(['Z', 'z']) {
            (c, 0.0)
        } else if let Some(i) = t.rfind(['+', '-']).filter(|i| *i > 0) {
            let (c, o) = t.split_at(i);
            let sign = if o.starts_with('-') { -1.0 } else { 1.0 };
            let (oh, om) = o[1..].split_once(':').unwrap_or((&o[1..], "0"));
            (c, sign * (num(oh)? * 3600 + num(om)? * 60) as f64)
        } else {
            (t, 0.0)
        };
        let mut c = clock.split(':');
        let h = num(c.next()?)?;
        let mi = num(c.next()?)?;
        let sec: f64 = c.next().map_or(Some(0.0), |x| x.parse().ok())?;
        if h > 23 || mi > 59 || !(0.0..61.0).contains(&sec) {
            return None;
        }
        secs += (h * 3600 + mi * 60) as f64 + sec - offset;
    }
    Some(secs)
}

/// Seconds since 1970 written as `2026-12-08T09:00:00Z`.
pub fn rfc3339(t: f64) -> String {
    let secs = t.floor() as i64;
    let (days, rest) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // civil_from_days
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// The wait's deadline: kept in the checkpoint from its first try on, so a restart or a retry doesn't move it.
fn deadline(
    ctx: &StepCtx<'_>,
    first: impl FnOnce() -> Result<f64, StepError>,
) -> Result<(f64, Value), StepError> {
    let mut cp = ctx.checkpoint.load().unwrap_or_else(|| json!({}));
    if !cp.is_object() {
        cp = json!({});
    }
    if let Some(t) = cp.get("until").and_then(Value::as_f64) {
        return Ok((t, cp));
    }
    let t = first()?;
    cp["until"] = json!(t);
    ctx.checkpoint.save(&cp)?;
    Ok((t, cp))
}

fn pending(until: f64, why: String) -> StepError {
    let left = (until - now()).clamp(1.0, LOOK_AGAIN_S).ceil() as u64;
    StepError::pending(left, why).with_kind("waiting")
}

/// `flow.sleep`: passes its value on after a while (`for`: 30s, 5m, 2h, 1d) or at a time (`until`, or the `until`
/// input).
pub struct Sleep {
    spec: StepSpec,
}

impl Default for Sleep {
    fn default() -> Sleep {
        Sleep::new()
    }
}

impl Sleep {
    pub fn new() -> Sleep {
        Sleep {
            spec: StepSpec::new(SLEEP, 1, Class::Io)
                .title("Sleep")
                .doc(
                    "Waits, then passes its value on: for a while (`for`: 30s, 5m, 2h, 1d) or until a time (`until`, \
                     2026-12-08T09:00:00Z, or the `until` input). The wait takes no place in any lane and survives \
                     a restart.",
                )
                .group("control")
                .role(Role::Control)
                .input(Port::new("value", PortType::Any).optional().doc("passed on when the wait is over"))
                .input(Port::new("until", PortType::Any).optional().doc("a time to wait until (over `for`)"))
                .output(Port::new("value", PortType::Any).doc("the value it was given (true when none)"))
                .params(json!({"type": "object", "properties": {
                    "for": {"type": "string", "description": "how long: 30s, 5m, 2h, 1d"},
                    "until": {"type": "string", "description": "until when: 2026-12-08T09:00:00Z"}}}))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for Sleep {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let (until, _) = deadline(&ctx, || {
            let given = inputs
                .get("until")
                .filter(|v| !v.is_null())
                .or_else(|| ctx.params.get("until").filter(|v| !v.is_null()));
            if let Some(v) = given {
                return when_of(v).map_err(params_error);
            }
            match ctx.params.get("for").and_then(Value::as_str) {
                Some(f) => Ok(now() + parse_duration(f).map_err(params_error)?),
                None => Err(params_error(
                    "a sleep needs `for` (30s, 5m, 2h) or `until` (a time)",
                )),
            }
        })?;
        if now() >= until {
            let v = match inputs.get("value") {
                Some(v) if !v.is_null() => v.clone(),
                _ => Value::Bool(true),
            };
            return Ok(StepOutputs::default().value("value", v));
        }
        Err(pending(until, format!("sleeping until {}", rfc3339(until))))
    }
}

/// `flow.wait_event`: waits for an event (by name; about this resource unless `match` is `any`; with an `if` test on
/// its data) for up to `timeout`, then passes it on (`event`), or null with `timed_out` true.
pub struct WaitEvent {
    spec: StepSpec,
}

impl Default for WaitEvent {
    fn default() -> WaitEvent {
        WaitEvent::new()
    }
}

/// What a `flow.wait_event` node listens for, from its params.
pub fn wait_match(params: &Value) -> Result<EventMatch, String> {
    let m: EventMatch = serde_json::from_value(params.clone())
        .map_err(|e| format!("a wait for an event needs `event` (a name): {e}"))?;
    if let Some(p) = m.check().into_iter().next() {
        return Err(p);
    }
    Ok(m)
}

impl WaitEvent {
    pub fn new() -> WaitEvent {
        WaitEvent {
            spec: StepSpec::new(WAIT_EVENT, 1, Class::Io)
                .title("Wait for an event")
                .doc(
                    "Waits for an event (tag.added, media.transcribed, or any name sent to POST /api/events or by a \
                     webhook) about this resource (`match`: resource), or any event of the name (`match`: any), \
                     whose data passes the `if` test, for up to `timeout` (7d by default). Puts out the event, or \
                     null with `timed_out` true when the time is up. Only events after the wait starts count.",
                )
                .group("control")
                .role(Role::Control)
                .input(Port::new("value", PortType::Any).optional().doc("passed on when the wait is over"))
                .output(Port::new("event", PortType::Json).doc("the event (name, resources, data), or null"))
                .output(Port::new("timed_out", PortType::Json).doc("true when the time ran out"))
                .output(Port::new("value", PortType::Any).doc("the value it was given (true when none)"))
                .params(json!({"type": "object", "properties": {
                    "event": {"type": "string", "description": "the event's name: tag.added, invoice.paid"},
                    "match": {"type": "string", "enum": ["resource", "any"], "default": "resource",
                              "description": "resource: about this resource; any: any event of the name"},
                    "if": {"type": "object", "description": "a test on the event's data: {\"path\": \"/tag\", \"cmp\": \"eq\", \"value\": \"ok\"}"},
                    "timeout": {"type": "string", "default": DEFAULT_TIMEOUT, "description": "how long to wait: 30m, 1d"}},
                    "required": ["event"]}))
                .memo(false),
        }
    }
}

#[async_trait::async_trait]
impl Step for WaitEvent {
    fn spec(&self) -> &StepSpec {
        &self.spec
    }

    async fn run(&self, ctx: StepCtx<'_>, inputs: Inputs) -> Result<StepOutputs, StepError> {
        let m = wait_match(ctx.params).map_err(params_error)?;
        let (until, cp) = deadline(&ctx, || {
            let t = ctx
                .params
                .get("timeout")
                .and_then(Value::as_str)
                .unwrap_or(DEFAULT_TIMEOUT);
            Ok(now() + parse_duration(t).map_err(params_error)?)
        })?;
        let value = match inputs.get("value") {
            Some(v) if !v.is_null() => v.clone(),
            _ => Value::Bool(true),
        };
        if let Some(ev) = cp.get("event").filter(|e| !e.is_null()) {
            return Ok(StepOutputs::default()
                .value("event", ev.clone())
                .value("timed_out", Value::Bool(false))
                .value("value", value));
        }
        if now() >= until {
            return Ok(StepOutputs::default()
                .value("event", Value::Null)
                .value("timed_out", Value::Bool(true))
                .value("value", value));
        }
        Err(pending(until, format!("waiting for the event {}", m.event)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!(
            when_of(&json!("2026-12-08T00:00:00Z")).unwrap(),
            1_796_688_000.0
        );
        assert_eq!(when_of(&json!(12.5)).unwrap(), 12.5);
        assert!(when_of(&json!("tomorrow")).is_err());
        assert_eq!(rfc3339(1_796_688_000.0), "2026-12-08T00:00:00Z");
        assert_eq!(
            parse_rfc3339("2026-12-08T05:00:00+05:00").unwrap(),
            1_796_688_000.0
        );
        assert_eq!(parse_rfc3339("1970-01-01").unwrap(), 0.0);
        assert!(wait_match(&json!({"event": "tag.added", "match": "any"})).is_ok());
        assert!(wait_match(&json!({})).is_err());
    }
}
