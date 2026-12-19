# Create a temporary test crate to use the existing fixture_db helper.
set -eu
repo=$(git rev-parse --show-toplevel)
B="$repo/sasoo/backend-rust"
out=$1
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$B/target}"
tmp="$out/build/sasoo/backend-rust"
mkdir -p "$tmp/tests"
cd "$tmp"
for f in Cargo.toml Cargo.lock build.rs src examples resources migrations vendor tests/fixtures tests/support; do
    ln -s "$B/$f" "$f"
done
ln -s "$B/../backend" ../backend
ln -s "$B/../contract-fixtures" ../contract-fixtures
sed '/^async fn fixture(root:/,$d' "$B/tests/synthetic_server_binary.rs" >tests/g2_seed.rs
cat >>tests/g2_seed.rs <<'RS'
#[tokio::test]
async fn seed() {
    let root = std::env::current_dir().unwrap().join("rust");
    let bytes = fs::read(root.join("synthetic/papers/1/config.json")).unwrap();
    let config = sasoo_backend::analysis::config::resolve_config(&serde_json::from_slice(&bytes).unwrap()).unwrap();
    fixture_db(&root,&config,"pending").await;
}
RS
cargo +1.94.1 test --release --offline --locked --features pdf-xberg-native --test g2_seed --no-run --message-format=json > "$out/build.jsonl"
python3 - "$out" <<'PY'
from pathlib import Path
import json, shutil, sys
root = Path(sys.argv[1])
for line in (root / "build.jsonl").read_text().splitlines():
    row = json.loads(line)
    if row.get("executable") and row["target"]["name"] in ("sasoo-backend", "g2_seed"):
        shutil.copy2(row["executable"], root / row["target"]["name"])
PY
test -x "$out/sasoo-backend"
test -x "$out/g2_seed"
