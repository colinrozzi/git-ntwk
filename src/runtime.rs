//! The Theater runtime git-ntwk runs in, and the root actor in it.
//!
//! One runtime per process. In it, one actor of the host's, the root (`app/`), which is the app: the
//! host grants it everything the app may reach, and it spawns its children, each with a share of that
//! (each from the manifest beside its actor). So the tree is
//!
//! ```text
//! git-app               granted here
//!   ├── ntwk-node         ntwk's node/manifest.toml
//!   ├── git-core          core/manifest.toml
//!   ├── git-reconcile     reconcile/manifest.toml, on the node that tells of repos
//!   └── git-webhooks      webhooks/manifest.toml, there too, if webhooks come to it
//! ```
//!
//! and nothing in it reaches further than the root's grant below: the files under its folder, your key
//! `ntwk-me`, its node's own (`ntwk-node-*`, as the node names it), listening where it syncs (and connecting
//! anywhere: peers), and spawning children of the packages built in here, and only those. The node that tells
//! of repos also has the key `ntwk-git`, GitHub's API to ask, and the address webhooks come to.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ntwk_host::theater;
use serde::Serialize;
use theater::actor::ActorHandle;
use theater::config::actor_manifest::{FileSystemHandlerConfig, HandlerConfig, HttpClientHandlerConfig, ManifestConfig};
use theater::config::inheritance::{HandlerInheritance, HandlerPermissionPolicy};
use theater::config::permissions::RuntimePermissions;
use theater::handler::HandlerRegistry;
use theater::id::TheaterId;
use theater::messages::{default_init_state, TheaterCommand};
use theater::pack_bridge::Value;
use theater::utils::ResourceCache;
use theater_handler_filesystem::FileSystemHandler;
use theater_handler_http_client::HttpClientHandler;
use theater_handler_keys::{KeysHandler, KeysHandlerConfig};
use theater_handler_lifecycle::LifecycleHandler;
use theater_handler_message_server::{MessageRouter, MessageServerHandler};
use theater_handler_random::{RandomHandler, RandomHandlerConfig};
use theater_handler_rpc::RpcHandler;
use theater_handler_runtime::{RuntimeHandler, RuntimeHostConfig};
use theater_handler_self::{SelfHandler, SelfHostConfig};
use theater_handler_tcp::{TcpHandler, TcpHandlerConfig};
use theater_handler_timer::{TimerHandler, TimerHandlerConfig};
use tokio::sync::{mpsc, oneshot};

use crate::Tells;

/// The root actor, built from app/
const APP_WASM: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/app/target/wasm32-unknown-unknown/release/git_app.wasm"));
/// The git core, composed by build.sh
pub const CORE_WASM: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/build/git-core.wasm"));
/// The adapter, two actors, built from reconcile/ and webhooks/
const RECONCILE_WASM: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/reconcile/target/wasm32-unknown-unknown/release/git_reconcile.wasm"));
const WEBHOOKS_WASM: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/webhooks/target/wasm32-unknown-unknown/release/git_webhooks.wasm"));

/// May spawn its own children, only of the packages built in here, and do nothing else to other
/// actors. The children may not drop `built_in_only`: nothing in the tree runs wasm that isn't
/// this binary's
const CHILDREN: RuntimePermissions = RuntimePermissions { inspect: false, mutate: false, children: true, built_in_only: true };

/// A runtime, running
pub struct Runtime {
    pub commands: mpsc::UnboundedSender<TheaterCommand>,
    pub router: MessageRouter,
}

/// Where the app listens
fn listens(sync: &str, tells: &Tells) -> Vec<String> {
    [sync, &tells.webhooks].into_iter().filter(|a| !a.is_empty()).map(str::to_string).collect()
}

/// The hosts it asks: GitHub's API's, if it tells of repos
fn asks(tells: &Tells) -> Vec<String> {
    if tells.repos.is_empty() {
        return Vec::new();
    }
    let url = if tells.api.is_empty() { "https://api.github.com" } else { &tells.api };
    let host = url.split("//").nth(1).and_then(|rest| rest.split(['/', ':']).next());
    host.map(str::to_string).into_iter().collect()
}

/// Start a runtime: its handlers, and the packages its actors may spawn by name. With `logs`,
/// what its actors log goes to stdout
///
/// - self, rpc, message-server (`router`), random, timer (the time), lifecycle (watching children)
/// - filesystem, rooted at `home`; keys, from the folder `keys`
/// - tcp: listening on `sync` and where webhooks come, connecting anywhere; http-client: GitHub's API
/// - runtime: spawning children, of the packages built in: ntwk-node, git-core, git-reconcile and git-webhooks
pub fn start(home: &Path, keys: &Path, sync: &str, tells: &Tells, logs: bool) -> Result<Runtime, String> {
    for p in [home.to_path_buf(), keys.to_path_buf()] {
        std::fs::create_dir_all(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    let (tx, rx) = mpsc::unbounded_channel();
    let router = MessageRouter::new();
    let mut registry = HandlerRegistry::new();
    registry.register(SelfHandler::new(SelfHostConfig {}, tx.clone(), None).with_show_logs(logs));
    registry.register(RpcHandler::new(tx.clone()));
    registry.register(MessageServerHandler::new(None, router.clone()));
    registry.register(RandomHandler::new(RandomHandlerConfig::default()));
    registry.register(TimerHandler::new(TimerHandlerConfig::default()));
    registry.register(LifecycleHandler::new(tx.clone()));
    registry.register(FileSystemHandler::new(FileSystemHandlerConfig { path: Some(home.to_path_buf()), new_dir: None, allowed_commands: None }, None));
    registry.register(KeysHandler::new(KeysHandlerConfig { dir: Some(keys.to_path_buf()) }));
    registry.register(TcpHandler::new(TcpHandlerConfig { allowed_listen: Some(listens(sync, tells)), allowed_connect: None, ..Default::default() }));
    registry.register(HttpClientHandler::new(HttpClientHandlerConfig { allowed_hosts: asks(tells) }));
    registry.register(
        RuntimeHandler::new(RuntimeHostConfig {}, Some(CHILDREN))
            .with_built_in("ntwk-node", Arc::new(ntwk_host::NODE_WASM.to_vec()))
            .with_built_in("git-core", Arc::new(CORE_WASM.to_vec()))
            .with_built_in("git-reconcile", Arc::new(RECONCILE_WASM.to_vec()))
            .with_built_in("git-webhooks", Arc::new(WEBHOOKS_WASM.to_vec())),
    );
    let tx_rt = tx.clone();
    tokio::spawn(async move {
        match theater::theater_runtime::TheaterRuntime::new(tx_rt, rx, registry, Arc::new(ResourceCache::new()), theater_native::TokioSpawn).await {
            Ok(mut rt) => {
                let _ = rt.run().await;
            }
            Err(e) => eprintln!("git-ntwk: the runtime didn't start: {e}"),
        }
    });
    Ok(Runtime { commands: tx, router })
}

#[derive(Serialize)]
struct Keys {
    keys: Vec<String>,
}

#[derive(Serialize)]
struct Tcp {
    allowed_listen: Vec<String>,
}

impl Runtime {
    /// Spawn the root actor with the app's grant: `home`'s files, your key and its node's, listening on `sync`, and
    /// spawning children; and with repos to tell of, what that takes
    pub async fn spawn_root(&self, home: &Path, sync: &str, tells: &Tells) -> Result<ActorHandle, String> {
        let also = (!tells.repos.is_empty()).then_some("ntwk-git");
        let keys = ["ntwk-me", "ntwk-node-*"].into_iter().chain(also).map(str::to_string).collect();
        let handlers = vec![
            HandlerConfig::unit("self"),
            HandlerConfig::unit("rpc"),
            HandlerConfig::unit("message-server"),
            HandlerConfig::unit("random"),
            HandlerConfig::unit("timer"),
            HandlerConfig::unit("lifecycle"),
            HandlerConfig::unit("runtime"),
            HandlerConfig::new("filesystem", FileSystemHandlerConfig { path: Some(PathBuf::from(home)), new_dir: None, allowed_commands: None }),
            HandlerConfig::new("keys", Keys { keys }),
            HandlerConfig::new("tcp", Tcp { allowed_listen: listens(sync, tells) }),
            HandlerConfig::new("http-client", HttpClientHandlerConfig { allowed_hosts: asks(tells) }),
        ];
        let manifest = ManifestConfig {
            name: "git-app".to_string(),
            version: "0.1.0".to_string(),
            package: "git-app.wasm".to_string(),
            description: None,
            long_description: None,
            initial_state: None,
            static_package: false,
            permission_policy: HandlerPermissionPolicy { runtime: HandlerInheritance::Restrict(CHILDREN), ..Default::default() },
            handlers,
        };
        let (s_tx, s_rx) = oneshot::channel();
        self.commands
            .send(TheaterCommand::SetupActor {
                wasm_bytes: APP_WASM.to_vec(),
                name: Some("git-app".to_string()),
                manifest: Some(manifest),
                init_state: default_init_state(),
                response_tx: s_tx,
                subscription_tx: None,
                parent_id: None,
            })
            .map_err(|e| e.to_string())?;
        let id = s_rx.await.map_err(|e| e.to_string())?.map_err(|e| format!("git-app: {e:?}"))?;
        let handle = self.handle(id).await?;
        ntwk_host::call(&handle, "theater:simple/actor.init", vec![]).await.map_err(|e| format!("git-app didn't start: {e}"))?;
        Ok(handle)
    }

    /// An actor's handle, by id
    pub async fn handle(&self, id: TheaterId) -> Result<ActorHandle, String> {
        let (h_tx, h_rx) = oneshot::channel();
        self.commands.send(TheaterCommand::GetActorHandle { actor_id: id, response_tx: h_tx }).map_err(|e| e.to_string())?;
        h_rx.await.map_err(|e| e.to_string())?.ok_or_else(|| format!("{id}: no such actor"))
    }

    /// Stop an actor (a test's way to see the root start it again)
    pub async fn stop(&self, id: TheaterId) -> Result<(), String> {
        let (tx, rx) = oneshot::channel();
        self.commands.send(TheaterCommand::StopActor { actor_id: id, response_tx: tx }).map_err(|e| e.to_string())?;
        rx.await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())
    }
}

/// Call the root
pub async fn call(root: &ActorHandle, f: &str, args: Vec<Value>) -> Result<Value, String> {
    ntwk_host::call(root, f, args).await
}
