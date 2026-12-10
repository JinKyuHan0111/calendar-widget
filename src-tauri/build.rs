use std::path::Path;

fn main() {
    embed_google_client();
    tauri_build::build()
}

/// OAuth 클라이언트 ID/시크릿을 실행 파일에 넣는다. 넣어 두면 위젯에서 ID를 입력할 필요 없이
/// "Google 계정으로 로그인" 버튼만 누르면 된다.
///
/// 읽는 순서:
/// 1. 환경 변수 GOOGLE_CLIENT_ID / GOOGLE_CLIENT_SECRET
/// 2. src-tauri/google_client.json
///    (Google Cloud Console에서 받은 JSON 그대로, 또는 {"client_id": "...", "client_secret": "..."})
///
/// 둘 다 없으면 아무것도 넣지 않고, 위젯 설정 화면에서 직접 입력하는 방식으로 동작한다.
/// google_client.json 은 .gitignore 되어 있어 저장소에 올라가지 않는다.
fn embed_google_client() {
    const FILE: &str = "google_client.json";
    println!("cargo:rerun-if-changed={FILE}");
    println!("cargo:rerun-if-env-changed=GOOGLE_CLIENT_ID");
    println!("cargo:rerun-if-env-changed=GOOGLE_CLIENT_SECRET");

    let mut id = std::env::var("GOOGLE_CLIENT_ID").ok();
    let mut secret = std::env::var("GOOGLE_CLIENT_SECRET").ok();

    let path = Path::new(FILE);
    if id.is_none() && path.exists() {
        let text = std::fs::read_to_string(path).expect("google_client.json 을 읽지 못했습니다");
        // 메모장 등으로 저장하면 앞에 BOM이 붙을 수 있다.
        let json: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .expect("google_client.json 이 올바른 JSON이 아닙니다");
        if json.get("web").is_some() {
            panic!(
                "google_client.json 이 '웹 애플리케이션' 유형입니다. \
                 Google Cloud Console에서 '데스크톱 앱' 유형으로 클라이언트를 만들어 주세요."
            );
        }
        let root = json.get("installed").unwrap_or(&json);
        id = root.get("client_id").and_then(|v| v.as_str()).map(str::to_owned);
        secret = root
            .get("client_secret")
            .and_then(|v| v.as_str())
            .map(str::to_owned);
    }

    if let Some(id) = id.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()) {
        let secret = secret.unwrap_or_default();
        println!("cargo:rustc-env=GOOGLE_CLIENT_ID={id}");
        println!("cargo:rustc-env=GOOGLE_CLIENT_SECRET={}", secret.trim());
    }
}
