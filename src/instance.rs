use plugin_toolkit::anyhow::{anyhow, bail, Result};
use plugin_toolkit::contract::config::OrcaEnv;
use plugin_toolkit::instances::{instances, InstanceConfig, PluginInstance};
use plugin_toolkit::secrets::get_required;
use plugin_toolkit::tool_manifest::minimal_ctx;
use serde::Deserialize;

use crate::api::Immich;

pub type PluginInstanceOf = PluginInstance<ImmichInstance>;

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
pub struct ImmichInstance {
    pub base_url: String,
    #[serde(default)]
    pub scan_roots: Vec<String>,
}

impl InstanceConfig for ImmichInstance {
    const PLUGIN: &'static str = "immich";
}

pub fn all() -> Result<Vec<PluginInstance<ImmichInstance>>> {
    let mut ctx = minimal_ctx(OrcaEnv::default());
    ctx.set_plugin_principal(ImmichInstance::PLUGIN);
    instances::<ImmichInstance>(&ctx)
}

pub fn require(name: &str) -> Result<PluginInstance<ImmichInstance>> {
    let instance = all()?
        .into_iter()
        .find(|i| i.name == name)
        .ok_or_else(|| anyhow!("no immich instance `{name}`"))?;
    if !instance.enabled {
        bail!("immich instance `{name}` is disabled");
    }
    Ok(instance)
}

pub fn connect_to(instance: &PluginInstance<ImmichInstance>) -> Result<Immich> {
    let decl = instance
        .secrets
        .get("api_key")
        .ok_or_else(|| anyhow!("instance `{}` has no `api_key` secret", instance.name))?;
    let api_key = get_required(&decl.path.to_string())?;
    Ok(Immich::new(
        &instance.config.base_url,
        api_key.expose_secret(),
    ))
}

pub fn connect(name: &str) -> Result<Immich> {
    connect_to(&require(name)?)
}
