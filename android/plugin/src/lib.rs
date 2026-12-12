    use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tauri::{
    plugin::{Builder, TauriPlugin},
    Manager, Runtime,
};

#[cfg(target_os = "android")]
const PLUGIN_IDENTIFIER: &str = "app.lumen.plugin";

  #[derive(Debug, Clone)]
pub struct Error {
    pub code: String,
    pub message: String,
}

impl Error {
    fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

  #[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartRequest {
         pub config: String,
         pub asset_dir: String,
         pub excluded_apps: Vec<String>,
         pub included_apps: Vec<String>,
         pub server_name: String,
         pub dns: String,
    pub ipv6: bool,
    pub mtu: u32,
         pub auto_connect: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
         pub state: String,
    pub running: bool,
    #[serde(default)]
    pub error_code: Option<String>,
    #[serde(default)]
    pub error_message: Option<String>,
         #[serde(default)]
    pub started_at: Option<u64>,
    #[serde(default)]
    pub server_name: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Stats {
    pub up: u64,
    pub down: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledApp {
    pub package: String,
    pub label: String,
    pub system: bool,
}

#[derive(Deserialize)]
struct Granted {
    granted: bool,
}

#[derive(Deserialize)]
struct Ignored {
    ignored: bool,
}

#[derive(Deserialize)]
struct Apps {
    apps: Vec<InstalledApp>,
}

#[derive(Deserialize)]
struct Icons {
    icons: HashMap<String, String>,
}

#[derive(Deserialize)]
struct Version {
    version: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ValidateRequest<'a> {
    config: &'a str,
    asset_dir: &'a str,
}

#[derive(Serialize)]
struct IconsRequest<'a> {
    packages: &'a [String],
    size: u32,
}

#[cfg(target_os = "android")]
pub struct Lumen<R: Runtime>(tauri::plugin::PluginHandle<R>);

#[cfg(not(target_os = "android"))]
pub struct Lumen<R: Runtime>(std::marker::PhantomData<fn() -> R>);

impl<R: Runtime> Clone for Lumen<R> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<R: Runtime> Lumen<R> {
    #[cfg(target_os = "android")]
    async fn call<T: serde::de::DeserializeOwned>(
        &self,
        command: &str,
        payload: impl Serialize,
    ) -> Result<T> {
        use tauri::plugin::mobile::PluginInvokeError;
        self.0
            .run_mobile_plugin_async(command, payload)
            .await
            .map_err(|error| match error {
                PluginInvokeError::InvokeRejected(response) => Error::new(
                    response.code.as_deref().unwrap_or("ANDROID_FAILED"),
                    response.message.unwrap_or_default(),
                ),
                other => Error::new("ANDROID_FAILED", other.to_string()),
            })
    }

    #[cfg(not(target_os = "android"))]
    async fn call<T: serde::de::DeserializeOwned>(
        &self,
        _command: &str,
        _payload: impl Serialize,
    ) -> Result<T> {
        Err(Error::new(
            "PLATFORM_UNSUPPORTED",
            "The Lumen Android bridge only runs on Android",
        ))
    }

              pub async fn prepare(&self) -> Result<bool> {
        Ok(self.call::<Granted>("prepare", ()).await?.granted)
    }

         pub async fn start(&self, request: &StartRequest) -> Result<Status> {
        self.call("start", request).await
    }

    pub async fn stop(&self) -> Result<Status> {
        self.call("stop", ()).await
    }

    pub async fn status(&self) -> Result<Status> {
        self.call("status", ()).await
    }

    pub async fn stats(&self) -> Result<Stats> {
        self.call("stats", ()).await
    }

         pub async fn validate(&self, config: &str, asset_dir: &str) -> Result<()> {
        self.call::<serde_json::Value>("validate", ValidateRequest { config, asset_dir })
            .await
            .map(|_| ())
    }

              pub async fn start_probe(&self, config: &str, asset_dir: &str) -> Result<i64> {
        #[derive(Deserialize)]
        struct Probe {
            id: i64,
        }
        Ok(self
            .call::<Probe>("startProbe", ValidateRequest { config, asset_dir })
            .await?
            .id)
    }

    pub async fn stop_probe(&self, id: i64) -> Result<()> {
        #[derive(Serialize)]
        struct Probe {
            id: i64,
        }
        self.call::<serde_json::Value>("stopProbe", Probe { id })
            .await
            .map(|_| ())
    }

    pub async fn installed_apps(&self) -> Result<Vec<InstalledApp>> {
        Ok(self.call::<Apps>("installedApps", ()).await?.apps)
    }

         pub async fn app_icons(
        &self,
        packages: &[String],
        size: u32,
    ) -> Result<HashMap<String, String>> {
        Ok(self
            .call::<Icons>("appIcons", IconsRequest { packages, size })
            .await?
            .icons)
    }

    pub async fn core_version(&self) -> Result<String> {
        Ok(self.call::<Version>("coreVersion", ()).await?.version)
    }

         pub async fn open_url(&self, url: &str) -> Result<()> {
        #[derive(Serialize)]
        struct OpenUrl<'a> {
            url: &'a str,
        }
        self.call::<serde_json::Value>("openUrl", OpenUrl { url })
            .await
            .map(|_| ())
    }

         pub async fn set_launcher_icon(&self, icon: &str) -> Result<()> {
        #[derive(Serialize)]
        struct LauncherIcon<'a> {
            icon: &'a str,
        }
        self.call::<serde_json::Value>("setLauncherIcon", LauncherIcon { icon })
            .await
            .map(|_| ())
    }

         pub async fn move_to_background(&self) -> Result<()> {
        self.call::<serde_json::Value>("moveToBackground", ())
            .await
            .map(|_| ())
    }

         pub async fn open_vpn_settings(&self) -> Result<()> {
        self.call::<serde_json::Value>("openVpnSettings", ())
            .await
            .map(|_| ())
    }

    pub async fn battery_optimization_ignored(&self) -> Result<bool> {
        Ok(self
            .call::<Ignored>("batteryOptimization", ())
            .await?
            .ignored)
    }

    pub async fn request_battery_exemption(&self) -> Result<()> {
        self.call::<serde_json::Value>("requestBatteryExemption", ())
            .await
            .map(|_| ())
    }
}

pub trait LumenExt<R: Runtime> {
    fn lumen(&self) -> &Lumen<R>;
}

impl<R: Runtime, T: Manager<R>> LumenExt<R> for T {
    fn lumen(&self) -> &Lumen<R> {
        self.state::<Lumen<R>>().inner()
    }
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("lumen")
        .setup(|app, _api| {
            #[cfg(target_os = "android")]
            let lumen = Lumen(_api.register_android_plugin(PLUGIN_IDENTIFIER, "LumenPlugin")?);
            #[cfg(not(target_os = "android"))]
            let lumen = Lumen::<R>(std::marker::PhantomData);
            app.manage(lumen);
            Ok(())
        })
        .build()
}
