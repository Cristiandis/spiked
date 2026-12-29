import hashlib, io, json, os, pathlib, urllib.request, zipfile

REPO = "Roblox-DeployHistory-Updates/android-runner"
API = f"https://api.github.com/repos/{REPO}/releases"


def get(url):
    headers = {"User-Agent": "spiked-lock"}
    if url.startswith("https://api.github.com/") and os.environ.get("GH_TOKEN"):
        headers["Authorization"] = f"Bearer {os.environ['GH_TOKEN']}"
    with urllib.request.urlopen(urllib.request.Request(url, headers=headers)) as r:
        return r.read()


def find_release(wanted):
    if wanted:
        return json.loads(get(f"{API}/tags/{wanted}"))
    releases = json.loads(get(f"{API}?per_page=30"))
    stable = [r for r in releases if not r["prerelease"] and r["tag_name"].isdigit()]
    return max(stable, key=lambda r: int(r["tag_name"]))


release = find_release(os.environ.get("VERSION_CODE", "").strip())
code = int(release["tag_name"])
path = pathlib.Path(f"lock/compat-{int(os.environ.get('COMPAT') or 1)}.json")
old = json.loads(path.read_text()) if path.exists() else {}

if old.get("version_code") == code:
    print(f"already locked to {code}")
    raise SystemExit

assets = {a["name"]: a for a in release["assets"]}
names = [f"com.roblox.client-{code}.apk", f"com.roblox.client-config.arm64_v8a-{code}.apk"]
archives, lib_sha256 = [], None

for name in names:
    asset = assets[name]
    data = get(asset["browser_download_url"])
    digest = hashlib.sha256(data).hexdigest()
    if len(data) != asset["size"] or asset.get("digest") not in (None, f"sha256:{digest}"):
        raise SystemExit(f"{name}: size or digest mismatch")
    with zipfile.ZipFile(io.BytesIO(data)) as apk:
        if "lib/arm64-v8a/libroblox.so" in apk.namelist():
            lib_sha256 = hashlib.sha256(apk.read("lib/arm64-v8a/libroblox.so")).hexdigest()
    archives.append({"name": name, "size": len(data), "sha256": digest})

if not lib_sha256:
    raise SystemExit("libroblox.so not found")

lock = {
    "release": old.get("release", 0) + 1,
    "version_name": release["name"].split()[0],
    "version_code": code,
    "base_url": f"https://github.com/{REPO}/releases/download/{code}/",
    "lib_sha256": lib_sha256,
    "archives": archives,
}
path.parent.mkdir(exist_ok=True)
path.write_text(json.dumps(lock, indent=2) + "\n")
print(f"locked {lock['version_name']} ({code})")
