//! 名称と識別子。値はリポジトリ直下の brand.env から埋め込む。

pub const NAME: &str = env!("BRAND_NAME");
pub const NAME_JA: &str = env!("BRAND_NAME_JA");
/// 実行ファイル、設定フォルダ、mutex などに使う識別子。
pub const ID: &str = env!("BRAND_ID");
pub const PUBLISHER: &str = env!("BRAND_PUBLISHER");
pub const VERSION: &str = env!("BRAND_VERSION");
/// ソースコードの場所。
pub const SOURCE: &str = env!("BRAND_SOURCE");
