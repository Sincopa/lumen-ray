use crate::{
    services::vpn_service,
    storage::{
        repository::{Repository, RepositoryStore},
        secure::{OsSecretStore, SecretStore},
    },
    subscription::{parser, uri},
    xray::{bundle, config},
};
const VLESS:&str="vless://00000000-0000-4000-8000-000000000001@example.com:443?type=ws&security=tls&sni=example.com&path=%2Fvpn#Example";

mod audit_regressions;
mod auto_probe;
mod auto_routing;
mod connection_performance;
mod dns_fallback;
mod native;
mod reliability;
mod subscription_compat;

mod balancer;
mod geo;
mod hwid_tests;
mod repository;
mod routing;
mod subscriptions;
