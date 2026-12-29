use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::{Answer, Called, Graph, Limits, Node, Rel, ask, kind};

/// Four people, two recordings, a place.
fn harbour() -> Graph {
    let mut g = Graph::new();
    let mut n = |id: &str, labels: &[&str], props: Value| {
        g.node(Node {
            id: id.into(),
            labels: labels.iter().map(|l| l.to_string()).collect(),
            props: props.as_object().cloned().unwrap_or_default(),
        })
    };
    let wren = n(
        "v1",
        &["Person", "Topic"],
        json!({"name": "Wren", "minutes": 40}),
    );
    let finch = n("v2", &["Person"], json!({"name": "Finch", "minutes": 12.5}));
    let ash = n("v3", &["Person"], json!({"name": "Ash", "minutes": 7}));
    let elm = n("v4", &["Person"], json!({"name": "Elm"}));
    let tide = n(
        "m1",
        &["Recording"],
        json!({"name": "Tide talk", "recorded": "2026-05-01"}),
    );
    let boat = n(
        "m2",
        &["Recording"],
        json!({"name": "Boat plans", "recorded": "2026-06-01"}),
    );
    let whitby = n("e1", &["Place", "Topic"], json!({"name": "Whitby"}));
    let mut l = |from, to, k: &str, props: Value| {
        g.link(Rel {
            from,
            to,
            kind: kind(k),
            props: props.as_object().cloned().unwrap_or_default(),
        });
    };
    l(wren, tide, "spoke in", json!({"minutes": 30}));
    l(finch, tide, "spoke in", json!({"minutes": 10}));
    l(finch, boat, "spoke in", json!({"minutes": 2.5}));
    l(ash, boat, "spoke in", json!({"minutes": 7}));
    l(whitby, tide, "mentioned in", json!({"times": 4}));
    l(wren, whitby, "lives in", json!({}));
    l(wren, finch, "works with", json!({}));
    let _ = elm;
    g
}

fn limits() -> Limits<'static> {
    Limits {
        patience: Duration::from_secs(5),
        rows: 100,
        call: &|name, g| {
            (name == "degree").then(|| Called {
                columns: vec!["score"],
                rows: (0..g.nodes().len() as u32)
                    .map(|n| (n, vec![json!(g.out[n as usize].len())]))
                    .collect(),
            })
        },
        known: &["degree"],
    }
}

fn all(q: &str) -> Answer {
    ask(&harbour(), q, &Map::new(), &limits()).unwrap_or_else(|e| panic!("{q}: {e}"))
}

/// The rows, a thing as its name.
fn rows(q: &str) -> Value {
    fn plain(v: &Value) -> Value {
        match v {
            Value::Object(o) if o.contains_key("node") => o["name"].clone(),
            Value::Object(o) if o.contains_key("link") => o["link"].clone(),
            Value::Array(a) => a.iter().map(plain).collect(),
            v => v.clone(),
        }
    }
    all(q)
        .rows
        .iter()
        .map(|r| r.iter().map(plain).collect::<Value>())
        .collect()
}

fn no(q: &str) -> String {
    match ask(&harbour(), q, &Map::new(), &limits()) {
        Err(e) => e.0,
        Ok(a) => panic!("{q}: {a:?}"),
    }
}

#[test]
fn patterns_are_found() {
    for (q, want) in [
        (
            "MATCH (p:Person) RETURN p.name ORDER BY p.name",
            json!([["Ash"], ["Elm"], ["Finch"], ["Wren"]]),
        ),
        (
            "match (p:person {name: 'Wren'})-[:`works with`]->(o) return o",
            json!([["Finch"]]),
        ),
        (
            "MATCH (a)-[:WORKS_WITH]-(b) RETURN a, b ORDER BY a.name",
            json!([["Finch", "Wren"], ["Wren", "Finch"]]),
        ),
        (
            "MATCH (a)<-[:WORKS_WITH]-(b) RETURN a, b",
            json!([["Finch", "Wren"]]),
        ),
        // who has been in a recording with Wren
        (
            "MATCH (:Person {name: 'Wren'})-[:SPOKE_IN]->(r)<-[:SPOKE_IN]-(o) RETURN o.name, r.name",
            json!([["Finch", "Tide talk"]]),
        ),
        (
            "MATCH (r:Recording)<-[s:SPOKE_IN]-(p) WHERE s.minutes > 5 AND r.recorded >= '2026-06' RETURN p.name",
            json!([["Ash"]]),
        ),
        (
            "MATCH (a:Person), (b:Place) RETURN a.name, b.name ORDER BY a.name LIMIT 2",
            json!([["Ash", "Whitby"], ["Elm", "Whitby"]]),
        ),
        ("MATCH (n:Place|Recording) RETURN count(n)", json!([[3]])),
        ("MATCH (n:Person:Topic) RETURN n", json!([["Wren"]])),
        (
            "MATCH (n) WHERE n:Topic AND NOT n:Person RETURN n",
            json!([["Whitby"]]),
        ),
        // the same thing twice in a pattern
        (
            "MATCH (a)-[:LIVES_IN]->(w)-[:MENTIONED_IN]->(r)<-[:SPOKE_IN]-(a) RETURN a, w, r",
            json!([["Wren", "Whitby", "Tide talk"]]),
        ),
        // no link is used twice
        (
            "MATCH (a:Person {name: 'Ash'})-[:SPOKE_IN]->(r)<-[:SPOKE_IN]-(b) RETURN b",
            json!([["Finch"]]),
        ),
        (
            "MATCH (a {name: 'Ash'}) MATCH (a)-[:SPOKE_IN]->(r) RETURN r",
            json!([["Boat plans"]]),
        ),
    ] {
        assert_eq!(rows(q), want, "{q}");
    }
}

#[test]
fn paths() {
    for (q, want) in [
        (
            "MATCH p = shortestPath((a {name: 'Ash'})-[*]-(b {name: 'Whitby'})) RETURN length(p), nodes(p)",
            json!([[4, ["Ash", "Boat plans", "Finch", "Tide talk", "Whitby"]]]),
        ),
        (
            "MATCH (a {name: 'Wren'}), (b {name: 'Tide talk'}) MATCH p = allShortestPaths((a)-[*]-(b)) RETURN length(p)",
            json!([[1]]),
        ),
        (
            "MATCH (a {name: 'Ash'})-[r*2]-(b) RETURN b, r",
            json!([["Finch", ["SPOKE_IN", "SPOKE_IN"]]]),
        ),
        (
            "MATCH (a {name: 'Ash'})-[*1..2]-(b) RETURN b",
            json!([["Boat plans"], ["Finch"]]),
        ),
        (
            "MATCH (a {name: 'Ash'})-[*0..1]->(b) RETURN b",
            json!([["Ash"], ["Boat plans"]]),
        ),
        (
            "MATCH p = (a {name: 'Finch'})<-[:WORKS_WITH]-(b)-[:LIVES_IN]->(c) RETURN p",
            json!([[["Finch", "WORKS_WITH", "Wren", "LIVES_IN", "Whitby"]]]),
        ),
        (
            "MATCH p = shortestPath((a {name: 'Elm'})-[*]-(b {name: 'Ash'})) RETURN p",
            json!([]),
        ),
        (
            "MATCH (b {name: 'Whitby'}), p = shortestPath((a {name: 'Ash'})-[:SPOKE_IN|MENTIONED_IN*..4]-(b)) RETURN [n IN nodes(p) | n.name][0]",
            json!([["Ash"]]),
        ),
    ] {
        assert_eq!(rows(q), want, "{q}");
    }
    let a = all("MATCH (a {name: 'Wren'})-[r:LIVES_IN]->() RETURN r");
    assert_eq!((a.nodes.len(), a.links.len()), (2, 1));
    assert_eq!(a.links[0].kind, "LIVES_IN");
}

#[test]
fn counting_and_shaping() {
    for (q, want) in [
        (
            "MATCH (p:Person)-[s:SPOKE_IN]->() RETURN p.name AS who, count(*) AS n, sum(s.minutes) AS m ORDER BY n DESC, who",
            json!([["Finch", 2, 12.5], ["Ash", 1, 7], ["Wren", 1, 30]]),
        ),
        (
            "MATCH (p:Person) OPTIONAL MATCH (p)-[:SPOKE_IN]->(r) RETURN p.name, collect(r.name) ORDER BY p.name",
            json!([
                ["Ash", ["Boat plans"]],
                ["Elm", []],
                ["Finch", ["Tide talk", "Boat plans"]],
                ["Wren", ["Tide talk"]]
            ]),
        ),
        (
            "MATCH (p:Person) RETURN count(p), count(p.minutes), min(p.minutes), max(p.minutes), avg(p.minutes) > 19",
            json!([[4, 3, 7, 40, true]]),
        ),
        ("MATCH (p:Nobody) RETURN count(*)", json!([[0]])),
        ("MATCH (p:Nobody) RETURN p.name, count(*)", json!([])),
        (
            "MATCH (p:Person)-[:SPOKE_IN]->(r) WITH r, count(p) AS n WHERE n > 1 RETURN r.name ORDER BY r.name",
            json!([["Boat plans"], ["Tide talk"]]),
        ),
        (
            "MATCH (p:Person) WHERE NOT (p)-[:SPOKE_IN]->() RETURN p.name",
            json!([["Elm"]]),
        ),
        (
            "MATCH (p:Person) WHERE EXISTS { (p)-[s:SPOKE_IN]->() WHERE s.minutes > 20 } RETURN p.name",
            json!([["Wren"]]),
        ),
        (
            "MATCH (p:Person) RETURN p.name, COUNT { (p)-[:SPOKE_IN]->() } AS n ORDER BY n DESC LIMIT 1",
            json!([["Finch", 2]]),
        ),
        (
            "MATCH (p:Person)-->(x) RETURN count(DISTINCT p)",
            json!([[3]]),
        ),
        (
            "MATCH (p:Person)-->() RETURN DISTINCT p.name ORDER BY p.name DESC SKIP 1",
            json!([["Finch"], ["Ash"]]),
        ),
        (
            "MATCH (p:Person) RETURN p.name ORDER BY p.minutes DESC LIMIT 2",
            json!([["Elm"], ["Wren"]]),
        ),
        (
            "MATCH (p:Person)-->() RETURN p.name ORDER BY count(*) DESC LIMIT 1",
            json!([["Wren"]]),
        ),
        (
            "UNWIND [3, 1, 2] AS x WITH x ORDER BY x RETURN collect(x)",
            json!([[[1, 2, 3]]]),
        ),
        (
            "RETURN 1 AS x UNION RETURN 1 AS x UNION RETURN 2 AS x",
            json!([[1], [2]]),
        ),
        ("RETURN 1 AS x UNION ALL RETURN 1 AS x", json!([[1], [1]])),
        (
            "CALL degree() YIELD node AS n, score WHERE score > 1 RETURN n.name, score ORDER BY score DESC",
            json!([["Wren", 3], ["Finch", 2]]),
        ),
        (
            "MATCH (p:Person) WITH p ORDER BY p.name LIMIT 1 MATCH (p)-->(r) RETURN r.name",
            json!([["Boat plans"]]),
        ),
        (
            "MATCH (p:Person {name: 'Elm'}) OPTIONAL MATCH (p)-->(x) OPTIONAL MATCH (x)-->(y) RETURN x, y",
            json!([[null, null]]),
        ),
    ] {
        assert_eq!(rows(q), want, "{q}");
    }
}

#[test]
fn sums_words_and_lists() {
    for (e, want) in [
        ("1 + 2 * 3 ^ 2", json!(19.0)),
        ("7 / 2", json!(3)),
        ("7 / 2.0", json!(3.5)),
        ("-(2 - 5) % 2", json!(1)),
        ("1 < 2 <= 2", json!(true)),
        ("1 <-1", json!(false)),
        ("null = null", json!(null)),
        ("null IS NULL AND 1 IS NOT NULL", json!(true)),
        ("false AND null", json!(false)),
        ("true OR null", json!(true)),
        ("NOT null", json!(null)),
        ("true XOR true", json!(false)),
        (
            "'Whitby' STARTS WITH 'Wh' AND 'Whitby' ENDS WITH 'by' AND 'Whitby' CONTAINS 'hit'",
            json!(true),
        ),
        ("'Whitby' =~ '(?i)w.*'", json!(true)),
        ("'Whitby' =~ 'hit'", json!(false)),
        ("2 IN [1, 2]", json!(true)),
        ("3 IN [1, null]", json!(null)),
        ("[1, 2, 3][-1]", json!(3)),
        ("[1, 2, 3][1..]", json!([2, 3])),
        ("[1, 2, 3][..-1]", json!([1, 2])),
        ("range(1, 3) + 4", json!([1, 2, 3, 4])),
        (
            "[x IN range(1, 5) WHERE x % 2 = 1 | x * x]",
            json!([1, 9, 25]),
        ),
        (
            "all(x IN [1, 2] WHERE x > 0) AND any(x IN [1, 2] WHERE x > 1) AND none(x IN [] WHERE x) AND single(x IN [1, 2] WHERE x = 1)",
            json!(true),
        ),
        ("CASE 2 WHEN 1 THEN 'a' WHEN 2 THEN 'b' END", json!("b")),
        ("CASE WHEN 1 > 2 THEN 'a' ELSE 'c' END", json!("c")),
        ("{a: 1, b: [2]}.b[0]", json!(2)),
        ("'a' + 1", json!("a1")),
        (
            "toUpper(substring('harbour', 0, 3)) + right('tide', 2)",
            json!("HARde"),
        ),
        ("size(split('a,b,c', ','))", json!(3)),
        ("toInteger('42') + size('né')", json!(44)),
        ("coalesce(null, 'x')", json!("x")),
        ("round(2.345, 2)", json!(2.35)),
        ("'it\\'s' // a remark", json!("it's")),
        ("(1) - (2)", json!(-1)),
    ] {
        assert_eq!(rows(&format!("RETURN {e}\n AS x")), json!([[want]]), "{e}");
    }
    let p = json!({"who": "Wren"});
    let a = ask(
        &harbour(),
        "MATCH (p {name: $who}) RETURN p.minutes",
        p.as_object().expect("map"),
        &limits(),
    )
    .expect("answer");
    assert_eq!(
        (a.rows, a.columns),
        (vec![vec![json!(40)]], vec!["p.minutes".to_string()])
    );
}

#[test]
fn it_only_reads_and_says_what_is_wrong() {
    for q in [
        "CREATE (n)",
        "MATCH (n) DELETE n",
        "MATCH (n) DETACH DELETE n",
        "MATCH (n) SET n.name = 'x'",
        "MATCH (n) REMOVE n.name",
        "MERGE (n:Person {name: 'x'})",
        "MATCH (n) FOREACH (x IN [1] | SET n.a = x)",
        "LOAD CSV FROM 'file:///etc/passwd' AS l RETURN l",
        "drop index x",
    ] {
        assert!(no(q).contains("only reads"), "{q}: {}", no(q));
    }
    for (q, says) in [
        ("", "Write a query"),
        ("MATCH (n)", "stops where"),
        ("MATCH (n) RETURN m", "m isn't the name"),
        ("MATCH (n RETURN n", "“RETURN” is where ) should be"),
        ("MATCH (n) RETURN n.name = 'x", "quote is missing"),
        (
            "MATCH (n) WHERE count(n) > 1 RETURN n",
            "count() can be in RETURN",
        ),
        ("CALL nothing() YIELD node RETURN node", "CALL knows degree"),
        ("CALL degree() YIELD rank RETURN rank", "gives node, score"),
        ("RETURN nope(1)", "no nope()"),
        ("RETURN $x", "$x needs a value"),
        ("RETURN 1 / 0", "divided by 0"),
        ("RETURN 'a' =~ '('", "isn't a pattern"),
        ("RETURN 1 AS a, 2 AS a", "Two columns"),
        ("MATCH (n) RETURN n LIMIT 'x'", "whole number"),
        ("UNWIND range(1, 10000000) AS x RETURN x", "over a million"),
    ] {
        assert!(no(q).contains(says), "{q}: {}", no(q));
    }
    assert!(
        no(&format!("RETURN {}1{}", "(".repeat(5000), ")".repeat(5000)))
            .contains("nested too deep")
    );
    assert!(
        no(&format!(
            "RETURN {}1{} AS x",
            "({a: ".repeat(300),
            "})".repeat(300)
        ))
        .contains("nested too deep")
    );
    assert_eq!(
        rows(&format!("RETURN 0{} AS x", " + 1".repeat(4900))),
        json!([[4900]])
    );
    assert_eq!(
        rows(&format!("RETURN {}true AS x", "NOT ".repeat(4001))),
        json!([[false]])
    );
    assert!(no(&format!("RETURN {}1", "NOT ".repeat(4000))).contains("true or false"));
}

#[test]
fn a_query_that_never_ends_is_ended() {
    let mut g = Graph::new();
    let n: Vec<u32> = (0..60)
        .map(|i| {
            g.node(Node {
                id: format!("n{i}"),
                labels: vec!["X".into()],
                props: Map::new(),
            })
        })
        .collect();
    for a in &n {
        for b in &n {
            g.link(Rel {
                from: *a,
                to: *b,
                kind: "L".into(),
                props: Map::new(),
            });
        }
    }
    let l = Limits {
        patience: Duration::from_millis(100),
        ..limits()
    };
    let e = ask(&g, "MATCH (a)-[*]-(b) RETURN count(*)", &Map::new(), &l).expect_err("ended");
    assert!(e.0.contains("too long"), "{e}");
    // (and one with a limit needs only that many)
    let a = ask(&g, "MATCH (a)-[*]-(b) RETURN a, b LIMIT 5", &Map::new(), &l).expect("five");
    assert_eq!((a.rows.len(), a.cut), (5, false));
    let a = ask(&g, "MATCH (a), (b) RETURN a.id", &Map::new(), &l).expect("rows");
    assert_eq!((a.rows.len(), a.cut), (100, true));
}

#[test]
fn a_thing_known_twice_is_one() {
    let mut g = harbour();
    let n = g.node(Node {
        id: "v4".into(),
        labels: vec!["Topic".into(), "person".into()],
        props: json!({"name": "Someone else", "born": 1970})
            .as_object()
            .cloned()
            .unwrap_or_default(),
    });
    let elm = &g.nodes()[n as usize];
    assert_eq!(elm.labels, ["Person", "Topic"]);
    assert_eq!(
        (elm.props["name"].clone(), elm.props["born"].clone()),
        (json!("Elm"), json!(1970))
    );
    assert_eq!(kind(" lives  in, with "), "LIVES_IN_WITH");
    let (things, links) = g.kinds();
    assert_eq!((things[0].name.as_str(), things[0].count), ("Person", 4));
    assert_eq!((links[0].name.as_str(), links[0].count), ("SPOKE_IN", 4));
    assert_eq!(
        links[0].between,
        [("Person".to_string(), "Recording".to_string())]
    );
}
