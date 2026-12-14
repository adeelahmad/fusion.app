//! Any operation of [`super::model`], from snake_case params to a snake_case answer, in its service's own
//! protocol: `aws.call("sqs", "SendMessage", &json!({"queue_url": q, "message_body": "hi"}), json!({}))`.
//!
//! Params may use AWS's own member names too (`QueueUrl`), so a Step Functions definition's `Parameters` work
//! as written. A param the operation doesn't take is refused with the ones it does. Blob members in JSON
//! bodies are given as base64, as AWS takes them; a payload (S3's object, Lambda's event) is sent as given, or
//! from a file of the work folder with `extra.body_file`, and an answer's payload is saved to a file with
//! `extra.save_to`.

use serde_json::{Map, Value, json};

use super::model::{OPS, SERVICES, SHAPES};
use super::shape::{Kind, Loc, Op, Protocol, Service, Shape};
use super::xml::Element;
use super::{Answer, Aws, Fault};
use crate::sigv4::encode;

/// An operation by its model and name (`("sqs", "SendMessage")`).
pub fn op(model: &str, name: &str) -> Option<&'static Op> {
    OPS.iter()
        .find(|o| o.name == name && SERVICES[o.service].model == model)
}

/// The operations Fusion's model has, as `model:Operation`.
pub fn known() -> Vec<String> {
    OPS.iter()
        .map(|o| format!("{}:{}", SERVICES[o.service].model, o.name))
        .collect()
}

impl Aws {
    /// One call of an operation (see the module's doc). The answer, snake_case.
    pub fn call(
        &self,
        model: &str,
        name: &str,
        params: &Value,
        extra: Value,
    ) -> Result<Value, Fault> {
        let what = format!("{model} {name}");
        let o = op(model, name).ok_or_else(|| {
            Fault::setup(
                &what,
                "Fusion doesn't know this operation (rust/tools/aws_models/ops.txt)",
            )
        })?;
        let svc = &SERVICES[o.service];
        let input = &SHAPES[o.input];
        let empty = json!({});
        let params = if params.is_null() { &empty } else { params };
        let obj = params
            .as_object()
            .ok_or_else(|| Fault::setup(&what, "its params must be an object"))?;
        for k in obj.keys() {
            if input.member(k).is_none() {
                return Err(Fault::setup(
                    &what,
                    format!("it takes no param `{k}` (it takes: {})", input.names()),
                ));
            }
        }
        let base = self.service_url(svc.prefix, svc.model);
        let r = match svc.protocol {
            Protocol::Json10 | Protocol::Json11 => {
                let body = to_json(input, params, &what)?.to_string();
                let v = if svc.protocol == Protocol::Json10 {
                    "1.0"
                } else {
                    "1.1"
                };
                self.send(
                    svc.signing,
                    "POST",
                    &format!("{base}/"),
                    vec![
                        ("content-type".into(), format!("application/x-amz-json-{v}")),
                        ("x-amz-target".into(), format!("{}.{}", svc.target, o.name)),
                    ],
                    Some(&body),
                    extra,
                )
            }
            Protocol::Query | Protocol::Ec2Query => {
                let mut pairs = vec![
                    ("Action".to_string(), o.name.to_string()),
                    ("Version".to_string(), svc.version.to_string()),
                ];
                flatten(svc.protocol, "", input, params, &mut pairs, &what)?;
                let form = pairs
                    .iter()
                    .map(|(k, v)| format!("{}={}", encode(k, false), encode(v, false)))
                    .collect::<Vec<_>>()
                    .join("&");
                self.send(
                    svc.signing,
                    "POST",
                    &format!("{base}/"),
                    vec![(
                        "content-type".into(),
                        "application/x-www-form-urlencoded; charset=utf-8".into(),
                    )],
                    Some(&form),
                    extra,
                )
            }
            Protocol::RestJson | Protocol::RestXml => {
                let req = rest(self, svc, o, input, obj, &base, &what)?;
                let has_file = extra.get("body_file").is_some();
                let body = if has_file { None } else { req.body.as_deref() };
                self.send(svc.signing, o.method, &req.url, req.headers, body, extra)
            }
        };
        let a = Aws::answer(&what, &r)?;
        read(svc, o, &a, &what)
    }

    /// A service's address: `<model>_endpoint`, `<signing>_endpoint` or `<prefix>_endpoint`, else `endpoint`,
    /// else AWS's.
    fn service_url(&self, prefix: &str, model: &str) -> String {
        for k in [model, prefix] {
            if let Some(e) = self.endpoints.get(k) {
                return e.clone();
            }
        }
        Aws::url(self, prefix)
    }
}

struct RestReq {
    url: String,
    headers: Vec<(String, String)>,
    body: Option<String>,
}

fn scalar_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Array(a) => a.iter().map(scalar_text).collect::<Vec<_>>().join(","),
        other => other.to_string(),
    }
}

fn rest(
    aws: &Aws,
    svc: &Service,
    o: &Op,
    input: &Shape,
    obj: &Map<String, Value>,
    base: &str,
    what: &str,
) -> Result<RestReq, Fault> {
    let (path, fixed) = o.uri.split_once('?').unwrap_or((o.uri, ""));
    let mut path = path.to_string();
    let mut query: Vec<(String, String)> = fixed
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (k.to_string(), v.to_string())
        })
        .collect();
    let mut headers = Vec::new();
    let mut body_members = Map::new();
    let mut payload: Option<String> = None;
    let mut bucket = String::new();
    for m in input.members {
        let found = obj
            .iter()
            .find(|(k, _)| input.member(k).is_some_and(|x| std::ptr::eq(x, m)));
        let Some((_, v)) = found else {
            if m.loc == Loc::Label {
                return Err(Fault::setup(
                    what,
                    format!("the param `{}` is needed", m.snake),
                ));
            }
            continue;
        };
        if v.is_null() {
            continue;
        }
        match m.loc {
            Loc::Label => {
                let text = scalar_text(v);
                if svc.protocol == Protocol::RestXml && m.wire_in == "Bucket" {
                    bucket = text.clone();
                }
                let greedy = format!("{{{}+}}", m.wire_in);
                let plain = format!("{{{}}}", m.wire_in);
                path = path
                    .replace(&greedy, &encode(&text, true))
                    .replace(&plain, &encode(&text, false));
            }
            Loc::Query => match v {
                Value::Array(a) => {
                    query.extend(a.iter().map(|x| (m.http.to_string(), scalar_text(x))))
                }
                _ => query.push((m.http.to_string(), scalar_text(v))),
            },
            Loc::QueryParams => {
                for (k, x) in v.as_object().into_iter().flatten() {
                    query.push((k.clone(), scalar_text(x)));
                }
            }
            Loc::Header => headers.push((m.http.to_ascii_lowercase(), scalar_text(v))),
            Loc::Prefix => {
                for (k, x) in v.as_object().into_iter().flatten() {
                    headers.push((
                        format!("{}{k}", m.http).to_ascii_lowercase(),
                        scalar_text(x),
                    ));
                }
            }
            Loc::Payload => {
                let shape = &SHAPES[m.shape];
                payload = Some(match (shape.kind, v) {
                    (Kind::Struct, _) if svc.protocol == Protocol::RestJson => {
                        to_json(shape, v, what)?.to_string()
                    }
                    (Kind::Struct, _) => {
                        return Err(Fault::setup(
                            what,
                            "XML request bodies aren't supported yet",
                        ));
                    }
                    (_, Value::String(s)) => s.clone(),
                    (_, other) => other.to_string(),
                });
            }
            Loc::Body => {
                body_members.insert(m.wire_in.to_string(), to_json(&SHAPES[m.shape], v, what)?);
            }
            Loc::Status => {}
        }
    }
    if path.contains('{') {
        return Err(Fault::setup(
            what,
            format!("the URI still has a part to fill: {path}"),
        ));
    }
    let body = match (payload, body_members.is_empty(), svc.protocol) {
        (Some(p), _, _) => Some(p),
        (None, false, Protocol::RestJson) => Some(Value::Object(body_members).to_string()),
        (None, false, _) => {
            return Err(Fault::setup(
                what,
                "XML request bodies aren't supported yet",
            ));
        }
        (None, true, _) => None,
    };
    if body.is_some()
        && svc.protocol == Protocol::RestJson
        && !headers.iter().any(|(k, _)| k == "content-type")
    {
        headers.push(("content-type".into(), "application/json".into()));
    }
    let q = query
        .iter()
        .map(|(k, v)| {
            if v.is_empty() && !k.is_empty() && fixed.split('&').any(|f| f == k) {
                encode(k, false)
            } else {
                format!("{}={}", encode(k, false), encode(v, false))
            }
        })
        .collect::<Vec<_>>()
        .join("&");
    let url = if svc.protocol == Protocol::RestXml && svc.model == "s3" {
        // S3: the bucket goes in the host (virtual-hosted) for AWS, in the path for a set address
        let rest = path
            .strip_prefix(&format!("/{}", encode(&bucket, false)))
            .unwrap_or(&path)
            .trim_start_matches('/');
        let key = rest.to_string();
        let mut u = aws.s3_url(&bucket, "");
        u.push_str(&key);
        u
    } else {
        format!("{base}{path}")
    };
    Ok(RestReq {
        url: if q.is_empty() {
            url
        } else {
            format!("{url}?{q}")
        },
        headers,
        body,
    })
}

/// A value in AWS's JSON form (member names on the wire).
fn to_json(shape: &Shape, v: &Value, what: &str) -> Result<Value, Fault> {
    Ok(match shape.kind {
        Kind::Struct => {
            let obj = v.as_object().ok_or_else(|| {
                Fault::setup(what, format!("expected an object with {}", shape.names()))
            })?;
            let mut out = Map::new();
            for (k, x) in obj {
                let m = shape.member(k).ok_or_else(|| {
                    Fault::setup(
                        what,
                        format!("no field `{k}` here (it takes: {})", shape.names()),
                    )
                })?;
                if !x.is_null() {
                    out.insert(m.wire_in.to_string(), to_json(&SHAPES[m.shape], x, what)?);
                }
            }
            Value::Object(out)
        }
        Kind::List => Value::Array(
            v.as_array()
                .ok_or_else(|| Fault::setup(what, format!("expected a list, got {v}")))?
                .iter()
                .map(|x| to_json(&SHAPES[shape.item], x, what))
                .collect::<Result<_, _>>()?,
        ),
        Kind::Map => Value::Object(
            v.as_object()
                .ok_or_else(|| Fault::setup(what, format!("expected an object, got {v}")))?
                .iter()
                .map(|(k, x)| Ok((k.clone(), to_json(&SHAPES[shape.item], x, what)?)))
                .collect::<Result<_, Fault>>()?,
        ),
        _ => v.clone(),
    })
}

/// A value flattened into Query form pairs under `prefix`.
fn flatten(
    proto: Protocol,
    prefix: &str,
    shape: &Shape,
    v: &Value,
    out: &mut Vec<(String, String)>,
    what: &str,
) -> Result<(), Fault> {
    let join = |a: &str, b: &str| {
        if a.is_empty() {
            b.to_string()
        } else {
            format!("{a}.{b}")
        }
    };
    match shape.kind {
        Kind::Struct => {
            let obj = v.as_object().ok_or_else(|| {
                Fault::setup(what, format!("expected an object with {}", shape.names()))
            })?;
            for (k, x) in obj {
                let m = shape.member(k).ok_or_else(|| {
                    Fault::setup(
                        what,
                        format!("no field `{k}` here (it takes: {})", shape.names()),
                    )
                })?;
                if x.is_null() {
                    continue;
                }
                let name = join(prefix, m.wire_in);
                let s = &SHAPES[m.shape];
                match s.kind {
                    Kind::List => {
                        let items = x
                            .as_array()
                            .ok_or_else(|| Fault::setup(what, format!("`{k}` must be a list")))?;
                        for (i, item) in items.iter().enumerate() {
                            let at = if m.flat || proto == Protocol::Ec2Query {
                                format!("{name}.{}", i + 1)
                            } else {
                                format!("{name}.{}.{}", s.item_name, i + 1)
                            };
                            flatten(proto, &at, &SHAPES[s.item], item, out, what)?;
                        }
                    }
                    Kind::Map => {
                        let entries = x.as_object().ok_or_else(|| {
                            Fault::setup(what, format!("`{k}` must be an object"))
                        })?;
                        for (i, (key, val)) in entries.iter().enumerate() {
                            let at = if m.flat {
                                format!("{name}.{}", i + 1)
                            } else {
                                format!("{name}.entry.{}", i + 1)
                            };
                            out.push((format!("{at}.{}", s.key_name), key.clone()));
                            flatten(
                                proto,
                                &format!("{at}.{}", s.value_name),
                                &SHAPES[s.item],
                                val,
                                out,
                                what,
                            )?;
                        }
                    }
                    _ => flatten(proto, &name, s, x, out, what)?,
                }
            }
        }
        Kind::List | Kind::Map => {
            return Err(Fault::setup(
                what,
                "a list or map can't stand on its own in a Query call",
            ));
        }
        _ => out.push((prefix.to_string(), scalar_text(v))),
    }
    Ok(())
}

/// The answer, snake_case.
fn read(svc: &Service, o: &Op, a: &Answer, what: &str) -> Result<Value, Fault> {
    let shape = &SHAPES[o.output];
    let mut out = match svc.protocol {
        Protocol::Json10 | Protocol::Json11 => from_json(shape, &a.json()),
        Protocol::Query => {
            let x = a.xml(what)?;
            let result = format!("{}Result", o.name);
            from_xml(svc.protocol, shape, x.find(&result).unwrap_or(&x))
        }
        Protocol::Ec2Query => from_xml(svc.protocol, shape, &a.xml(what)?),
        Protocol::RestJson | Protocol::RestXml => {
            let has_payload = shape.members.iter().any(|m| m.loc == Loc::Payload);
            let mut v = if has_payload || a.body.trim().is_empty() {
                json!({})
            } else if svc.protocol == Protocol::RestJson {
                from_json(shape, &a.json())
            } else {
                from_xml(svc.protocol, shape, &a.xml(what)?)
            };
            for m in shape.members {
                let val = match m.loc {
                    Loc::Header => {
                        let h = a.header(m.http);
                        if h.is_empty() {
                            continue;
                        }
                        typed(SHAPES[m.shape].kind, h)
                    }
                    Loc::Prefix => {
                        let p = m.http.to_ascii_lowercase();
                        let map: Map<String, Value> = a
                            .headers
                            .iter()
                            .filter_map(|(k, x)| Some((k.strip_prefix(&p)?.to_string(), x.clone())))
                            .collect();
                        if map.is_empty() {
                            continue;
                        }
                        Value::Object(map)
                    }
                    Loc::Status => json!(a.status),
                    Loc::Payload => {
                        let s = &SHAPES[m.shape];
                        if let Some(n) = a.saved {
                            json!({"saved": n})
                        } else if let Some(b) = &a.body_base64 {
                            json!({"base64": b})
                        } else if s.kind == Kind::Struct && svc.protocol == Protocol::RestJson {
                            from_json(s, &a.json())
                        } else if s.kind == Kind::Struct {
                            from_xml(svc.protocol, s, &a.xml(what)?)
                        } else {
                            Value::String(a.body.clone())
                        }
                    }
                    _ => continue,
                };
                v[m.snake] = val;
            }
            v
        }
    };
    if out.is_null() {
        out = json!({});
    }
    Ok(out)
}

/// A JSON answer with snake_case names.
fn from_json(shape: &Shape, v: &Value) -> Value {
    match shape.kind {
        Kind::Struct => {
            let Some(obj) = v.as_object() else {
                return v.clone();
            };
            let mut out = Map::new();
            for (k, x) in obj {
                match shape
                    .members
                    .iter()
                    .find(|m| m.wire_out == k || m.wire_in == k)
                {
                    Some(m) => {
                        out.insert(m.snake.to_string(), from_json(&SHAPES[m.shape], x));
                    }
                    None => {
                        out.insert(k.clone(), x.clone());
                    }
                }
            }
            Value::Object(out)
        }
        Kind::List => match v.as_array() {
            Some(a) => Value::Array(
                a.iter()
                    .map(|x| from_json(&SHAPES[shape.item], x))
                    .collect(),
            ),
            None => v.clone(),
        },
        Kind::Map => match v.as_object() {
            Some(o) => Value::Object(
                o.iter()
                    .map(|(k, x)| (k.clone(), from_json(&SHAPES[shape.item], x)))
                    .collect(),
            ),
            None => v.clone(),
        },
        _ => v.clone(),
    }
}

/// Text as the kind of value it is.
fn typed(kind: Kind, text: &str) -> Value {
    let t = text.trim();
    match kind {
        Kind::Int => t.parse::<i64>().map_or_else(|_| json!(t), |n| json!(n)),
        Kind::Float => t.parse::<f64>().map_or_else(|_| json!(t), |n| json!(n)),
        Kind::Bool => match t {
            "true" => json!(true),
            "false" => json!(false),
            _ => json!(t),
        },
        _ => json!(text),
    }
}

/// An XML answer as snake_case JSON.
fn from_xml(proto: Protocol, shape: &Shape, e: &Element) -> Value {
    match shape.kind {
        Kind::Struct => {
            let mut out = Map::new();
            for m in shape.members {
                if m.loc != Loc::Body {
                    continue;
                }
                let s = &SHAPES[m.shape];
                if m.attr {
                    if let Some((_, v)) = e.attrs.iter().find(|(k, _)| k == m.wire_out) {
                        out.insert(m.snake.to_string(), typed(s.kind, v));
                    }
                    continue;
                }
                let v = match s.kind {
                    Kind::List if m.flat && proto != Protocol::Ec2Query => {
                        let items: Vec<Value> = e
                            .all(m.wire_out)
                            .map(|c| from_xml(proto, &SHAPES[s.item], c))
                            .collect();
                        if items.is_empty() {
                            continue;
                        }
                        Value::Array(items)
                    }
                    Kind::List => match e.child(m.wire_out) {
                        Some(w) => Value::Array(
                            w.all(s.item_name)
                                .map(|c| from_xml(proto, &SHAPES[s.item], c))
                                .collect(),
                        ),
                        None => continue,
                    },
                    Kind::Map => {
                        let entries: Vec<&Element> = if m.flat {
                            e.all(m.wire_out).collect()
                        } else {
                            match e.child(m.wire_out) {
                                Some(w) => w.all("entry").collect(),
                                None => continue,
                            }
                        };
                        Value::Object(
                            entries
                                .iter()
                                .filter_map(|en| {
                                    let k = en.text_at(&[s.key_name])?.to_string();
                                    let v = en.child(s.value_name)?;
                                    Some((k, from_xml(proto, &SHAPES[s.item], v)))
                                })
                                .collect(),
                        )
                    }
                    _ => match e.child(m.wire_out) {
                        Some(c) => from_xml(proto, s, c),
                        None => continue,
                    },
                };
                out.insert(m.snake.to_string(), v);
            }
            Value::Object(out)
        }
        Kind::List => Value::Array(
            e.all(shape.item_name)
                .map(|c| from_xml(proto, &SHAPES[shape.item], c))
                .collect(),
        ),
        Kind::Map => Value::Object(
            e.all("entry")
                .filter_map(|en| {
                    Some((
                        en.text_at(&[shape.key_name])?.to_string(),
                        from_xml(proto, &SHAPES[shape.item], en.child(shape.value_name)?),
                    ))
                })
                .collect(),
        ),
        k => typed(k, &e.text),
    }
}
