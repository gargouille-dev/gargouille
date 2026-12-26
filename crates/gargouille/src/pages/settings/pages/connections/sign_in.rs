//! How a connection signs in, and the forge's login tool (`gh`, `glab`) which may give its token.

use gargouille_engine::LoginCliError;
use gpui_kit::SharedString;

use crate::text;

/// How the connection signs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SignIn {
    /// With the token of the forge's login tool (`gh`, `glab`), read once.
    LoginCli,
    /// With a token pasted.
    Token,
    /// Without an account: public data only.
    NoAccount,
}

/// What a way of signing in is called, `program` being the login tool's.
pub(super) fn sign_in_label(sign_in: SignIn, program: &str) -> SharedString {
    match sign_in {
        SignIn::LoginCli => rust_i18n::t!("settings.token.from_cli", program = program)
            .into_owned()
            .into(),
        SignIn::Token => text("settings.sign_in.token"),
        SignIn::NoAccount => text("settings.sign_in.none"),
    }
}

/// The message for a login tool that gave no token for `host`.
pub(super) fn login_cli_failed(program: &str, host: &str, error: LoginCliError) -> SharedString {
    let message = match error {
        LoginCliError::NoLogin { said } => {
            tracing::info!(program, said, "no login for the connection's host");
            rust_i18n::t!("settings.error.no_login", program = program, host = host)
        }
        LoginCliError::Run(error) => rust_i18n::t!("settings.error.login_cli", error = error),
    };
    message.into_owned().into()
}
