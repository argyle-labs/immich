plugin_toolkit::instrument::bootstrap!();
use plugin_toolkit::plugin::PluginServer;

fn main() -> plugin_toolkit::anyhow::Result<()> {
    PluginServer::named("immich", plugin_toolkit::plugin_version!())
        .service(immich::ImmichBackend::new("immich"))
        .diagnostics(immich::ImmichDiagnostics)
        .instance_config::<immich::instance::ImmichInstance>()
        .tools(["immich."])
        .serve()
}
