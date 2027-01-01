#![allow(clippy::disallowed_types)]

pub mod api;
pub mod instance;
pub mod scan;
pub mod tools;

#[cfg(test)]
mod testing;

use plugin_toolkit::contract::diagnostics::{
    DiagnoseArgs, DiagnosticsProvider, FindingKind, Severity,
};
use plugin_toolkit::contract::{BoxFuture, Finding};
use plugin_toolkit::service::{Runtime, ServiceBackend, ServiceCapability};

#[derive(Debug, Clone)]
pub struct ImmichBackend {
    provider: &'static str,
}

impl ImmichBackend {
    pub fn new(provider: &'static str) -> Self {
        Self { provider }
    }
}

impl ServiceBackend for ImmichBackend {
    fn provider(&self) -> &str {
        self.provider
    }

    fn runtimes(&self) -> Vec<Runtime> {
        vec![Runtime::Docker, Runtime::Podman, Runtime::Lxc, Runtime::Vm]
    }

    fn capabilities(&self) -> Vec<ServiceCapability> {
        vec![
            ServiceCapability::Deploy,
            ServiceCapability::Backup,
            ServiceCapability::Restore,
            ServiceCapability::Configure,
            ServiceCapability::Status,
        ]
    }

    fn default_port(&self) -> u16 {
        2283
    }

    fn data_paths(&self) -> Vec<String> {
        vec!["/config".to_string()]
    }
}

const UNREACHABLE: &str = "unreachable";

pub struct ImmichDiagnostics;

pub fn health_finding(instance: &str, probe: Result<String, String>) -> Finding {
    let (severity, cause) = match probe {
        Ok(version) => (Severity::Ok, format!("immich {version} answers")),
        Err(e) => (Severity::Crit, e),
    };
    Finding {
        source: "immich".into(),
        kind: UNREACHABLE.into(),
        subject: instance.into(),
        severity,
        cause,
        detail: String::new(),
        remediation: Vec::new(),
    }
}

async fn probe(instance: &instance::PluginInstanceOf) -> Result<String, String> {
    let c = instance::connect_to(instance).map_err(|e| e.to_string())?;
    let ping = c.ping().await.map_err(|e| e.to_string())?;
    if ping.res != "pong" {
        return Err(format!("ping answered `{}`", ping.res));
    }
    Ok(c.version().await.map_err(|e| e.to_string())?.semver())
}

impl DiagnosticsProvider for ImmichDiagnostics {
    fn name(&self) -> &str {
        "immich"
    }

    fn kinds(&self) -> Vec<FindingKind> {
        vec![UNREACHABLE.into()]
    }

    fn diagnose(
        &self,
        _args: DiagnoseArgs,
    ) -> BoxFuture<'_, plugin_toolkit::anyhow::Result<Vec<Finding>>> {
        Box::pin(async move {
            let mut findings = Vec::new();
            for i in instance::all()?.into_iter().filter(|i| i.enabled) {
                findings.push(health_finding(&i.name, probe(&i).await));
            }
            Ok(findings)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declares_provider() {
        assert_eq!(ImmichBackend::new("immich").provider(), "immich");
        assert_eq!(
            ImmichDiagnostics.kinds(),
            vec![FindingKind::from(UNREACHABLE)]
        );
    }

    #[test]
    fn health_finding_maps_probe() {
        assert_eq!(
            health_finding("a", Ok("3.3.5".into())).severity,
            Severity::Ok
        );
        let bad = health_finding("a", Err("refused".into()));
        assert_eq!(bad.severity, Severity::Crit);
        assert_eq!(bad.cause, "refused");
    }
}
