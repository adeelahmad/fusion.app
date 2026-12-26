//! Rented machines as nodes (ADR-109): the nodes side of `fusion-scale`'s pools.
//!
//! A rented machine is a peer like any node, with two differences:
//! - it's marked `options.rented: {pool}`, and nothing of the owner's catalogue goes to it or comes from it: the
//!   sync with it is the hello and the mesh only, and its requests other than the hello, the mesh's and the
//!   sandboxes' are refused ([`allows`]);
//! - its key is made here before it starts (it gets the key in its start-up script), so it's trusted from its
//!   first hello, and forgotten (and revoked on the mesh) when it stops.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock, RwLock, Weak};

use fusion_reads::py::s;
use fusion_scale::cloud::BoxFut;
use fusion_scale::{Boot, Joiner, Pool, Ticket};
use pycompat::{Dict, Py};

use crate::nodes::{self, get};
use crate::nodes_api::NodesApi;
use crate::peer;

fn d(pairs: Vec<(&str, Py)>) -> Dict {
    let mut out = Dict::new();
    for (k, v) in pairs {
        out.insert(s(k), v);
    }
    out
}

fn rented() -> &'static RwLock<HashSet<String>> {
    static R: OnceLock<RwLock<HashSet<String>>> = OnceLock::new();
    R.get_or_init(Default::default)
}

/// Whether the node is a rented machine (known once the pools started, or from its peer row).
pub fn is_rented(node: &str) -> bool {
    rented().read().map(|r| r.contains(node)).unwrap_or(false)
}

/// The peer row is a rented machine's.
pub fn row_is_rented(p: &Dict) -> bool {
    matches!(get(p, "options"), Py::Dict(o) if get(o, "rented").truthy())
}

fn mark(node: &str, on: bool) {
    if let Ok(mut r) = rented().write() {
        if on {
            r.insert(node.to_string());
        } else {
            r.remove(node);
        }
    }
}

/// What a rented machine may ask of this one: its hello, the mesh's requests, and the sandboxes' answers while a
/// sandbox runs there. Never the catalogue, and never a step run here for it (`step.*`, ADR-134).
pub fn allows(t: &str) -> bool {
    t == "hello" || t.starts_with("mesh.") || t.starts_with("sandbox.")
}

pub struct Rented {
    api: Weak<NodesApi>,
    home: PathBuf,
}

impl Rented {
    /// The nodes side of the pools; the rented machines already in the peers are remembered as such.
    pub fn new(api: &Arc<NodesApi>, home: PathBuf) -> Arc<Rented> {
        for p in api.peers_now().unwrap_or_default() {
            if row_is_rented(&p) {
                mark(&get(&p, "id").to_str(), true);
            }
        }
        Arc::new(Rented {
            api: Arc::downgrade(api),
            home,
        })
    }

    fn api(&self) -> Result<Arc<NodesApi>, String> {
        self.api
            .upgrade()
            .ok_or_else(|| "Fusion's nodes are shutting down".to_string())
    }

    /// The build a machine downloads: the pool's, else the latest public release's.
    fn build(pool: &Pool) -> Result<(String, String), String> {
        if !pool.binary_url.trim().is_empty() {
            return Ok((
                pool.binary_url.trim().into(),
                pool.binary_sha256.trim().into(),
            ));
        }
        let asset = crate::releases::latest("linux", "x86_64", None).map_err(|e| {
            format!(
                "no Fusion build for the machines to download ({e}); set the pool's build address and SHA-256 \
                 (a Linux build with the sandbox, somewhere the machine can download it)"
            )
        })?;
        let sum = crate::releases::expected_sum(&asset, None)?;
        Ok((asset.url, sum))
    }
}

fn error(e: fusion_config::PyError) -> String {
    e.message
}

impl Joiner for Rented {
    fn prepare<'a>(&'a self, pool: &'a Pool, name: &'a str) -> BoxFut<'a, Result<Ticket, String>> {
        Box::pin(async move {
            let api = self.api()?;
            let (url, sum) = {
                let pool = pool.clone();
                tokio::task::spawn_blocking(move || Rented::build(&pool))
                    .await
                    .map_err(|e| e.to_string())??
            };
            let private = peer::new_private_key().map_err(error)?;
            let ident = peer::Identity::new(private.to_vec()).map_err(error)?;
            let (hub_pubkey, hub_name) = api.me().map_err(error)?;
            let user_data = fusion_scale::join::user_data(&Boot {
                pool: pool.id.clone(),
                name: name.into(),
                binary_url: url,
                binary_sha256: sum,
                node_key: private.to_vec(),
                hub_pubkey,
                hub_name,
                max_hours: pool.max_hours,
            })?;
            let options = d(vec![("rented", Py::Dict(d(vec![("pool", s(&pool.id))])))]);
            let body = d(vec![
                ("pubkey", s(ident.pubkey())),
                ("name", s(name)),
                ("options", Py::Dict(options)),
            ]);
            api.trust(body).await.map_err(error)?;
            mark(&ident.id, true);
            Ok(Ticket {
                node: ident.id,
                user_data,
            })
        })
    }

    fn seen<'a>(&'a self, node: &'a str, address: &'a str) -> BoxFut<'a, ()> {
        Box::pin(async move {
            let Ok(api) = self.api() else { return };
            let at = format!("{address}:{}", nodes::DEFAULT_PORT);
            let body = d(vec![("addresses", Py::List(vec![s(at)]))]);
            if let Err(e) = api.change(node, body).await {
                fusion_reads::logs::warning(&format!(
                    "rented machine {node}: its address couldn't be noted: {}",
                    e.message
                ));
            }
        })
    }

    fn ready<'a>(&'a self, node: &'a str) -> BoxFut<'a, bool> {
        Box::pin(async move {
            let Ok(api) = self.api() else { return false };
            // a sync with a rented machine is its hello and the mesh only
            if api.sync(node).await.is_err() {
                return false;
            }
            let Some(p) = api
                .peers_now()
                .unwrap_or_default()
                .into_iter()
                .find(|p| get(p, "id").to_str() == node)
            else {
                return false;
            };
            let mesh = crate::sandboxes::mesh_network(&self.home);
            let (ok, _) = crate::sandboxes::allowed(&p, mesh);
            let info = match get(&p, "info") {
                Py::Dict(i) => i.clone(),
                _ => Dict::new(),
            };
            let on_mesh = ok
                .first()
                .is_some_and(|(_, how)| how.starts_with("over the mesh"));
            on_mesh && (get(&info, "sandbox").truthy() || get(&info, "steps").truthy())
        })
    }

    fn forget<'a>(&'a self, node: &'a str) -> BoxFut<'a, ()> {
        Box::pin(async move {
            mark(node, false);
            let Ok(api) = self.api() else { return };
            let name = api
                .peers_now()
                .unwrap_or_default()
                .into_iter()
                .find(|p| get(p, "id").to_str() == node)
                .map(|p| get(&p, "name").to_str());
            if let Some(name) = name {
                revoke_on_mesh(&self.home, &name);
            }
            if let Err(e) = api.forget(node).await {
                fusion_reads::logs::warning(&format!(
                    "rented machine {node} couldn't be forgotten: {}",
                    e.message
                ));
            }
        })
    }
}

/// Puts the pools in (ADR-109): the keeper starts now when there's a pool (or a machine left from before), or when
/// the first pool is saved. Needs the app's hooks (`fusion_scale::set_hooks`); without them nothing starts.
pub fn install(api: &Arc<NodesApi>, home: &std::path::Path) {
    let weak = Arc::downgrade(api);
    let h = home.to_path_buf();
    fusion_scale::set_starter(home, tokio::runtime::Handle::current(), move || {
        let api = weak.upgrade()?;
        let joiner: Arc<dyn Joiner> = Rented::new(&api, h.clone());
        Some(joiner)
    });
    let _ = fusion_scale::start_if_pools();
}

/// Its mesh certificate goes on the blocklist (the mesh device of that name, a Fusion machine).
fn revoke_on_mesh(home: &std::path::Path, name: &str) {
    let Ok(st) = fusion_mesh::mesh::load(home) else {
        return;
    };
    let now = fusion_mesh::api::now();
    for d in st
        .devices
        .iter()
        .filter(|d| d.kind == "fusion" && d.name == name && d.revoked.is_none())
    {
        let _ = fusion_mesh::mesh::revoke(home, &d.id, true, now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rented_machine_may_only_say_hello_join_the_mesh_and_run_sandboxes() {
        for ok in [
            "hello",
            "mesh.enrol",
            "mesh.key",
            "sandbox.rpc",
            "sandbox.run",
        ] {
            assert!(allows(ok), "{ok}");
        }
        for no in [
            "pull",
            "rows",
            "since",
            "put.audio",
            "folder",
            "remotes",
            "dbpedia",
            "workers",
            "step.run",
            "step.put",
        ] {
            assert!(!allows(no), "{no}");
        }
    }

    #[test]
    fn rented_rows_are_known_by_their_options() {
        let row = d(vec![(
            "options",
            Py::Dict(d(vec![("rented", Py::Dict(d(vec![("pool", s("gpu"))])))])),
        )]);
        assert!(row_is_rented(&row));
        assert!(!row_is_rented(&Dict::new()));
        mark("N1", true);
        assert!(is_rented("N1"));
        mark("N1", false);
        assert!(!is_rented("N1"));
    }
}
