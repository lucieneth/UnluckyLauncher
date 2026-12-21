/// PandoraLauncher's Azure client id. Borrowed for local development only:
/// our own (`de9f4927-...`) is waiting on Mojang approval. A user would see
/// "PandoraLauncher" on the consent screen, which is indistinguishable from
/// phishing, so release builds refuse to compile without our own id.
const BORROWED_DEV_CLIENT_ID: &str = "e5226706-5096-431d-9516-ae48fe263401";

pub const CLIENT_ID: &str = match option_env!("UNLUCKY_MSA_CLIENT_ID") {
    Some(id) => id,
    None => BORROWED_DEV_CLIENT_ID,
};

pub const IS_BORROWED_CLIENT_ID: bool = option_env!("UNLUCKY_MSA_CLIENT_ID").is_none();

#[cfg(not(debug_assertions))]
const _: () = assert!(
    !IS_BORROWED_CLIENT_ID,
    "release build needs UNLUCKY_MSA_CLIENT_ID: the borrowed PandoraLauncher client id must never ship"
);
pub const AUTH_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize";
pub const TOKEN_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/token";
pub const REDIRECT_URL_BASE: &str = "http://localhost:3160";
pub const REDIRECT_URL: &str = "http://localhost:3160/auth";
pub const SERVER_ADDRESS: &str = "127.0.0.1:3160";
pub const XBOX_AUTHENTICATE_URL: &str = "https://user.auth.xboxlive.com/user/authenticate";
pub const XSTS_AUTHORIZE_URL: &str = "https://xsts.auth.xboxlive.com/xsts/authorize";
pub const MINECRAFT_LOGIN_WITH_XBOX_URL: &str = "https://api.minecraftservices.com/authentication/login_with_xbox";
pub const MINECRAFT_PROFILE_URL: &str = "https://api.minecraftservices.com/minecraft/profile";
