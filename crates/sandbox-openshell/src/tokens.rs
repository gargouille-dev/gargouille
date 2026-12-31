//! The tokens a gateway keeps for the sandboxes made here: given with a sandbox, renewed, and removed
//! with it.

use gargouille_sandbox::{Error, Labels, Result, SandboxId, Secret};
use tonic::{Code, Status};

use crate::forge::{self, Bundle};
use crate::gateway::Calls;
use crate::protocol::openshell::datamodel::v1::{ObjectMeta, Provider};
use crate::protocol::openshell::v1::{
    CreateProviderRequest, DeleteProviderProfileRequest, DeleteProviderRequest, DetachSandboxProviderRequest,
    ImportProviderProfilesRequest, ListProviderProfilesRequest, ListProvidersRequest, ProviderProfileImportItem,
    UpdateProviderRequest,
};
use crate::provider::{OURS, Workspace, ours};

impl Workspace {
    /// Has the gateway keep `token` for the sandbox `bundle` is of.
    pub(crate) async fn keep(&self, calls: &mut Calls, bundle: &Bundle, token: &Secret) -> Result<()> {
        let request = ImportProviderProfilesRequest {
            workspace_scope: Some(self.scope()),
            profiles: vec![ProviderProfileImportItem {
                profile: Some(bundle.profile.clone()),
                source: "gargouille".to_owned(),
            }],
            ..ImportProviderProfilesRequest::default()
        };
        let imported = calls.import_provider_profiles(request).await;
        let imported = imported.map_err(|status| self.gateway.refused(&status))?.into_inner();
        if !imported.imported {
            let said: Vec<_> = imported.diagnostics.into_iter().map(|said| said.message).collect();
            return Err(Error::Failed(format!(
                "the gateway refused the rules of the repositories: {}",
                said.join("; ")
            )));
        }
        let request = CreateProviderRequest {
            workspace_scope: Some(self.scope()),
            provider: Some(Provider {
                metadata: Some(ObjectMeta {
                    name: bundle.profile.id.clone(),
                    labels: ours(&Labels::new()).collect(),
                    // Whose token it is, by the variable it goes in: to find it again (`keeping`). A
                    // label could not hold any name.
                    annotations: [(bundle.variable.to_owned(), token.name.clone())].into(),
                    ..ObjectMeta::default()
                }),
                r#type: bundle.profile.id.clone(),
                credentials: [(bundle.variable.to_owned(), token.value.clone())].into(),
                profile_workspace: self.name.clone(),
                ..Provider::default()
            }),
            ..CreateProviderRequest::default()
        };
        let created = calls.create_provider(request).await;
        created.map(drop).map_err(|status| self.gateway.refused(&status))
    }

    /// The providers made here that keep the secret `name`, and the variable each has it in.
    async fn keeping(&self, calls: &mut Calls, name: &str) -> Result<Vec<(String, String)>> {
        let mut request = ListProvidersRequest {
            workspace_scope: Some(self.scope()),
            label_selector: format!("{}={}", OURS.0, OURS.1),
            ..ListProvidersRequest::default()
        };
        let mut found = Vec::new();
        loop {
            let page = calls.list_providers(request.clone()).await;
            let page = page.map_err(|status| self.gateway.refused(&status))?.into_inner();
            for provider in page.providers.into_iter().filter_map(|provider| provider.metadata) {
                let kept = provider.annotations.into_iter().find(|(_, secret)| secret == name);
                found.extend(kept.map(|(variable, _)| (provider.name, variable)));
            }
            if page.next_page_token.is_empty() {
                return Ok(found);
            }
            request.page_token = page.next_page_token;
        }
    }

    /// Removes what was made for sandbox `id` beside it, tokens first. Found by the profiles, the
    /// first made and the last to go: what was cut short is finished by the next call.
    pub(crate) async fn forget(&self, calls: &mut Calls, id: &SandboxId) -> Result<()> {
        let refused = |status: Status| self.gateway.refused(&status);
        for name in self.profiles(calls, &forge::prefix(id.as_str())).await? {
            // The gateway keeps a provider in use, and a sandbox is in use until it is gone.
            let request = DetachSandboxProviderRequest {
                workspace_scope: Some(self.scope()),
                sandbox: id.as_str().to_owned(),
                provider: name.clone(),
                ..DetachSandboxProviderRequest::default()
            };
            match calls.detach_sandbox_provider(request).await {
                Err(status) if status.code() != Code::NotFound => return Err(refused(status)),
                _ => {}
            }
            let request = DeleteProviderRequest {
                workspace_scope: Some(self.scope()),
                name: name.clone(),
                allow_missing: true,
                ..DeleteProviderRequest::default()
            };
            calls.delete_provider(request).await.map_err(refused)?;
            let request = DeleteProviderProfileRequest {
                workspace_scope: Some(self.scope()),
                id: name,
                allow_missing: true,
                ..DeleteProviderProfileRequest::default()
            };
            calls.delete_provider_profile(request).await.map_err(refused)?;
        }
        Ok(())
    }

    /// The profiles whose name begins with `prefix`.
    async fn profiles(&self, calls: &mut Calls, prefix: &str) -> Result<Vec<String>> {
        let mut request = ListProviderProfilesRequest {
            workspace_scope: Some(self.scope()),
            ..ListProviderProfilesRequest::default()
        };
        let mut found = Vec::new();
        loop {
            let page = calls.list_provider_profiles(request.clone()).await;
            let page = page.map_err(|status| self.gateway.refused(&status))?.into_inner();
            let names = page.profiles.into_iter().map(|profile| profile.id);
            found.extend(names.filter(|name| name.starts_with(prefix)));
            if page.next_page_token.is_empty() {
                return Ok(found);
            }
            request.page_token = page.next_page_token;
        }
    }

    /// Gives the secret `name` its new `value` wherever it is kept, or takes it away.
    pub(crate) async fn renew(&self, name: &str, value: Option<&str>) -> Result<()> {
        let mut calls = self.gateway.calls().await?;
        let mut renewed = Ok(());
        for (provider, variable) in self.keeping(&mut calls, name).await? {
            let request = UpdateProviderRequest {
                workspace_scope: Some(self.scope()),
                provider: Some(Provider {
                    metadata: Some(ObjectMeta {
                        name: provider,
                        ..ObjectMeta::default()
                    }),
                    // An empty one is removed.
                    credentials: [(variable, value.unwrap_or_default().to_owned())].into(),
                    ..Provider::default()
                }),
                ..UpdateProviderRequest::default()
            };
            match calls.update_provider(request).await {
                // Its sandbox was destroyed meanwhile.
                Err(status) if status.code() == Code::NotFound => {}
                Err(status) => renewed = Err(self.gateway.refused(&status)),
                Ok(_) => {}
            }
        }
        renewed
    }
}
