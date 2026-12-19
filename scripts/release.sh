#!/usr/bin/env bash
# Release Bing Dynamic Desktop: build, zip, swap the Windows zip into dist/, commit, tag, push,
# publish a GitHub release with the zips, and check that installed copies will find it.
# Run it on Linux from a clean main whose Cargo.toml (and Cargo.lock) already has VERSION.
set -euo pipefail

REPO="19XZE4/BingDynamicDesktop"   # where installed copies look (REPO in src/update.rs)
BRANCH="main"
WIN_TARGET="x86_64-pc-windows-gnu"
BIN="bing-dynamic-desktop"

usage() {
  cat <<'EOF'
Usage: scripts/release.sh VERSION [--linux] [--dry-run] [--notes FILE] [--yes]

  VERSION       X.Y.Z (a leading v is fine). Must match Cargo.toml and be newer than the
                latest release, or installed copies won't update to it.
  --linux       also build natively and attach BingDynamicDesktop-vX.Y.Z-linux.zip
  --dry-run     check, build and zip, but only print the commands that would commit, tag,
                push and publish. With SKIP_BUILD=1 the builds are skipped too, and the
                existing builds (or stand-in files) are zipped.
  --notes FILE  release text in Markdown (default: the commits since the last tag)
  --yes         don't ask before publishing (it only asks in a terminal)

Needs git, zip, gh (signed in, with push access to the repo) and cargo with the
x86_64-pc-windows-gnu target and mingw-w64. COMMIT_TRAILERS adds lines to the commit message.
EOF
}

say()  { printf '\n==> %s\n' "$*"; }
info() { printf '    %s\n' "$*"; }
warn() { printf 'warning: %s\n' "$*" >&2; }
die()  { printf 'error: %s\n' "$*" >&2; exit 1; }

# A failed check stops a real release at once; a dry run lists them all and fails at the end.
PROBLEMS=0
problem() {
  if (( DRY_RUN )); then
    printf 'PROBLEM: %s\n' "$*" >&2
    PROBLEMS=$((PROBLEMS + 1))
  else
    die "$*"
  fi
}

# Print a command the way you'd type it, quoting only what needs it.
quote_args() {
  local a out=""
  for a in "$@"; do
    if [[ "$a" =~ ^[A-Za-z0-9_./:=@%+,-]+$ ]]; then
      out+=" $a"
    else
      out+=" '${a//\'/\'\\\'\'}'"
    fi
  done
  printf '%s\n' "${out# }"
}

# Run a command that changes the repo or GitHub; a dry run prints it instead.
run() {
  if (( DRY_RUN )); then
    printf '    [dry-run] %s\n' "$(quote_args "$@")"
  else
    "$@"
  fi
}

# Run a command, trying again after 2, 4, 8 and 16 s if it fails for what looks like a network
# reason (a rejection or a 4xx answer isn't retried).
retry() {
  local n=0 err="$WORK/retry.err"
  while true; do
    if "$@" 2>"$err"; then
      cat "$err" >&2
      return 0
    fi
    cat "$err" >&2
    if grep -qiE 'rejected|denied|authenticat|permission|returned error: 4|HTTP 4[0-9][0-9]' "$err"; then
      return 1
    fi
    if (( n == 4 )); then
      return 1
    fi
    n=$((n + 1))
    warn "trying again in $((1 << n)) s ($n of 4)"
    sleep $((1 << n))
  done
}

# gh_get ENDPOINT JQ: print the answer to a GitHub GET; returns 4 for "not found".
gh_get() {
  local out err="$WORK/gh.err"
  if out=$(gh api "$1" --jq "$2" 2>"$err"); then
    printf '%s\n' "$out"
    return 0
  fi
  if grep -q 'HTTP 404' "$err"; then
    return 4
  fi
  sed 's/^/    /' "$err" >&2
  return 1
}

# ver_gt A B: is version A (X.Y.Z) newer than B?
ver_gt() {
  local IFS=. i
  local -a a b
  read -r -a a <<<"$1"
  read -r -a b <<<"$2"
  for i in 0 1 2; do
    if (( 10#${a[i]:-0} > 10#${b[i]:-0} )); then return 0; fi
    if (( 10#${a[i]:-0} < 10#${b[i]:-0} )); then return 1; fi
  done
  return 1
}

sha256_of() {
  if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1
}
size_of() { wc -c <"$1" | tr -d ' '; }
human() {
  awk -v b="$1" 'BEGIN { split("bytes KB MB GB", u, " "); i = 1
    while (b >= 1024 && i < 4) { b /= 1024; i++ }
    if (i == 1) printf "%d %s", b, u[i]; else printf "%.1f %s", b, u[i] }'
}

# ---------------------------------------------------------------------------------------------

VERSION="" LINUX=0 DRY_RUN=0 NOTES="" YES=0
while (( $# )); do
  case "$1" in
    --linux) LINUX=1 ;;
    --dry-run) DRY_RUN=1 ;;
    --notes) (( $# >= 2 )) || die "--notes needs a file"; NOTES=$2; shift ;;
    --notes=*) NOTES=${1#--notes=} ;;
    -y|--yes) YES=1 ;;
    -h|--help) usage; exit 0 ;;
    -*) die "unknown option $1 (see --help)" ;;
    *) [[ -z "$VERSION" ]] || die "give just one VERSION (see --help)"; VERSION=${1#[vV]} ;;
  esac
  shift
done
if [[ -z "$VERSION" ]]; then usage >&2; exit 2; fi
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "VERSION should look like 0.3.1, not $VERSION"
SKIP_BUILD=${SKIP_BUILD:-0}
if [[ "$SKIP_BUILD" == 1 ]] && (( ! DRY_RUN )); then
  die "SKIP_BUILD=1 only works with --dry-run (a release is always built fresh)"
fi
if [[ -n "$NOTES" ]]; then
  [[ -f "$NOTES" && -r "$NOTES" ]] || die "can't read the notes file $NOTES"
  NOTES="$(cd "$(dirname "$NOTES")" && pwd)/$(basename "$NOTES")"
fi

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)
cd "$ROOT"
[[ "$(git rev-parse --show-toplevel 2>/dev/null)" == "$ROOT" ]] || die "$ROOT isn't a git checkout"

TAG="v$VERSION"
WIN_ZIP="BingDynamicDesktop-$TAG-windows.zip"
LINUX_ZIP="BingDynamicDesktop-$TAG-linux.zip"
TARGET_DIR=${CARGO_TARGET_DIR:-$ROOT/target}
case "$TARGET_DIR" in /*) ;; *) TARGET_DIR="$ROOT/$TARGET_DIR" ;; esac

WORK=$(mktemp -d "${TMPDIR:-/tmp}/bdd-release.XXXXXX")
if (( DRY_RUN )); then OUT="$WORK/out"; else OUT="$TARGET_DIR/release-zips/$TAG"; fi
HAVE_GH=1 CLEAN=1 NOTES_FILE="" RELEASE_ID="" CURRENT="" DONE=""
ZIPS=()

# ---------------------------------------------------------------------------------------------

check_tools() {
  local t
  for t in git zip; do
    command -v "$t" >/dev/null || die "$t isn't installed"
  done
  command -v sha256sum >/dev/null || command -v shasum >/dev/null || die "need sha256sum or shasum"
  if [[ "$SKIP_BUILD" != 1 ]]; then
    command -v cargo >/dev/null || die "cargo isn't installed"
  fi
  if ! command -v gh >/dev/null; then
    if (( DRY_RUN )); then
      warn "gh isn't installed, so the GitHub checks are skipped"
      HAVE_GH=0
    else
      die "gh isn't installed"
    fi
  fi
  if (( LINUX )) && [[ "$(uname -s)" != Linux ]]; then
    die "--linux builds natively, so run it on Linux"
  fi
}

check_repo() {
  say "Checking $TAG"
  local v url slug remote sha

  # Installed copies look for releases in update.rs's REPO; it has to be where this publishes.
  if [[ -f src/update.rs ]]; then
    v=$(sed -n 's/^pub const REPO: &str = "\([^"]*\)";.*/\1/p' src/update.rs)
    [[ -z "$v" || "$v" == "$REPO" ]] || problem "src/update.rs looks for releases in $v, but this script publishes to $REPO"
  fi
  url=$(git remote get-url origin 2>/dev/null) || url=""
  slug=$(printf '%s\n' "$url" | sed -E 's#^.*github\.com[:/]+##; s#\.git$##; s#/+$##' | tr '[:upper:]' '[:lower:]')
  [[ "$slug" == "$(printf '%s' "$REPO" | tr '[:upper:]' '[:lower:]')" ]] ||
    problem "origin is ${url:-missing}, not github.com/$REPO"

  v=$(awk -F'"' '/^\[/ { p = ($0 == "[package]") } p && /^version *=/ { print $2; exit }' Cargo.toml)
  [[ "$v" == "$VERSION" ]] || problem "Cargo.toml says version ${v:-?}, not $VERSION (bump it, build once, commit)"
  v=$(awk -F'"' -v n="$BIN" '$0 == "name = \"" n "\"" { f = 1; next } f && /^version = / { print $2; exit }' Cargo.lock 2>/dev/null || true)
  [[ "$v" == "$VERSION" ]] || problem "Cargo.lock says version ${v:-?}, not $VERSION (build once or run cargo update --workspace, then commit Cargo.lock)"

  v=$(git symbolic-ref --short -q HEAD || true)
  [[ "$v" == "$BRANCH" ]] || problem "on ${v:-a detached HEAD}, not $BRANCH"
  v=$(git status --porcelain)
  if [[ -n "$v" ]]; then
    CLEAN=0
    problem "the checkout has uncommitted changes:"$'\n'"$(printf '%s\n' "$v" | head -n 10 | sed 's/^/      /')"
  fi
  if git rev-parse -q --verify "refs/tags/$TAG" >/dev/null; then
    problem "tag $TAG already exists here"
  fi

  if remote=$(git ls-remote origin "refs/heads/$BRANCH" "refs/tags/$TAG" 2>"$WORK/ls-remote.err"); then
    if awk -v t="refs/tags/$TAG" '$2 == t || $2 == t "^{}" { f = 1 } END { exit !f }' <<<"$remote"; then
      problem "tag $TAG is already on origin"
    fi
    sha=$(awk -v b="refs/heads/$BRANCH" '$2 == b { print $1 }' <<<"$remote")
    if [[ -n "$sha" ]] && ! git merge-base --is-ancestor "$sha" HEAD 2>/dev/null; then
      problem "origin/$BRANCH has commits this checkout doesn't (pull first)"
    fi
    info "origin: ${url}"
  else
    problem "can't reach origin: $(tail -n 1 "$WORK/ls-remote.err")"
  fi
}

check_github() {
  if (( ! HAVE_GH )); then return; fi
  local out rc latest

  rc=0; out=$(gh_get "repos/$REPO" .permissions.push) || rc=$?
  if (( rc != 0 )); then
    problem "gh can't read github.com/$REPO (is it signed in?)"
    return
  fi
  [[ "$out" == true ]] || problem "gh's account can't push to $REPO"

  rc=0; out=$(gh_get "repos/$REPO/releases/latest" .tag_name) || rc=$?
  if (( rc == 4 )); then
    info "latest release: none yet, so $TAG will be the first"
  elif (( rc != 0 )); then
    problem "can't read the latest release of $REPO"
    return
  else
    latest=$(printf '%s' "$out" | sed -E 's/^[vV]//; s/[-+].*//')
    if ! [[ "$latest" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
      warn "the latest release's tag ($out) isn't vX.Y.Z; can't tell if $TAG is newer"
    elif ver_gt "$VERSION" "$latest"; then
      info "latest release: $out"
    else
      problem "$TAG isn't newer than the latest release ($out), so installed copies wouldn't take it"
    fi
  fi

  rc=0; gh_get "repos/$REPO/releases/tags/$TAG" .id >/dev/null || rc=$?
  if (( rc == 0 )); then
    problem "GitHub already has a release for $TAG"
  elif (( rc != 4 )); then
    problem "can't check whether GitHub has a release for $TAG"
  fi
}

make_notes() {
  mkdir -p "$OUT"
  if [[ -n "$NOTES" ]]; then
    NOTES_FILE=$NOTES
  else
    NOTES_FILE="$OUT/notes.md"
    local prev
    prev=$(git describe --tags --abbrev=0 --match 'v[0-9]*' 2>/dev/null || true)
    {
      if [[ -n "$prev" ]]; then
        printf 'Changes since %s:\n\n' "$prev"
        git log --no-merges --format='- %s' "$prev..HEAD"
        printf '\n'
      fi
      printf 'Windows: download %s, unzip it (keep WebView2Loader.dll next to the exe) and run %s.exe.\n' "$WIN_ZIP" "$BIN"
      if (( LINUX )); then
        printf 'Linux: download %s, unzip it and run %s.\n' "$LINUX_ZIP" "$BIN"
      fi
      printf '\nCopies that are already installed update themselves (Settings, Updates).\n'
    } >"$NOTES_FILE"
  fi
  say "Release text${NOTES:+ (from $NOTES)}"
  sed 's/^/    | /' "$NOTES_FILE"
}

build() {
  if [[ "$SKIP_BUILD" == 1 ]]; then
    say "Skipping the builds (SKIP_BUILD=1)"
    info "[skipped] cargo build --release --locked --target $WIN_TARGET"
    if (( LINUX )); then info "[skipped] cargo build --release --locked"; fi
    return
  fi
  say "Building for Windows ($WIN_TARGET)"
  cargo build --release --locked --target "$WIN_TARGET"
  if (( LINUX )); then
    say "Building for Linux"
    cargo build --release --locked
  fi
  # What gets tagged has to be exactly what was built.
  if (( CLEAN )) && [[ -n "$(git status --porcelain)" ]]; then
    problem "the build changed files in the checkout: $(git status --porcelain | head -n 5 | tr '\n' ' ')"
  fi
}

# artifact VAR PATH: set VAR to PATH, or in a SKIP_BUILD dry run to a stand-in if it's missing.
artifact() {
  local path=$2 use=$2
  if [[ -f "$path" ]]; then
    if [[ "$SKIP_BUILD" == 1 ]]; then info "using the existing ${path#"$ROOT"/}"; fi
  elif [[ "$SKIP_BUILD" == 1 ]]; then
    use="$WORK/stand-in/$(basename "$path")"
    mkdir -p "$WORK/stand-in"
    printf 'stand-in for %s (dry run)\n' "$(basename "$path")" >"$use"
    chmod +x "$use"
    info "no ${path#"$ROOT"/}, so a stand-in file is zipped"
  else
    die "the build didn't make $path"
  fi
  printf -v "$1" '%s' "$use"
}

# make_zip ZIP FILE...: ZIP holds one folder, named like the zip, with the files in it.
make_zip() {
  local zip=$1 folder=${1%.zip}
  shift
  rm -rf "${WORK:?}/stage/$folder"
  mkdir -p "$WORK/stage/$folder"
  cp "$@" "$WORK/stage/$folder/"
  rm -f "$OUT/$zip"
  (cd "$WORK/stage" && zip -qrX "$OUT/$zip" "$folder")
}

package() {
  say "Zipping into ${OUT#"$ROOT"/}"
  local exe dll lin z
  artifact exe "$TARGET_DIR/$WIN_TARGET/release/$BIN.exe"
  artifact dll "$TARGET_DIR/$WIN_TARGET/release/WebView2Loader.dll"
  make_zip "$WIN_ZIP" "$exe" "$dll" README.md
  ZIPS=("$OUT/$WIN_ZIP")
  if (( LINUX )); then
    artifact lin "$TARGET_DIR/release/$BIN"
    make_zip "$LINUX_ZIP" "$lin" README.md
    ZIPS+=("$OUT/$LINUX_ZIP")
  fi
  for z in "${ZIPS[@]}"; do
    info "$(basename "$z")  $(human "$(size_of "$z")")  sha256 $(sha256_of "$z")"
    if command -v unzip >/dev/null; then
      unzip -l "$z" | awk '/^-----/ { n++; next } n == 1 && $4 !~ /\/$/ {
        b = $1; u = "bytes"; if (b >= 1048576) { b /= 1048576; u = "MB" } else if (b >= 1024) { b /= 1024; u = "KB" }
        printf "      %9s %-5s  %s\n", (u == "bytes" ? b : sprintf("%.1f", b)), u, $4 }'
    fi
  done
}

confirm() {
  if (( DRY_RUN || YES )) || [[ ! -t 0 ]]; then return; fi
  local answer
  printf '\nCommit, tag, push and publish %s on github.com/%s? [y/N] ' "$TAG" "$REPO"
  read -r answer
  [[ "$answer" == [yY]* ]] || die "stopped; nothing was committed or published"
}

# ---------------------------------------------------------------------------------------------
# The steps that change things. If one fails, on_exit prints the commands for the rest.

step_commit() {
  say "Committing dist/$WIN_ZIP"
  local old
  git ls-files -- 'dist/BingDynamicDesktop-*.zip' | while IFS= read -r old; do
    if [[ "$old" != "dist/$WIN_ZIP" ]]; then run git rm -q -- "$old"; fi
  done
  if [[ ! -d dist ]]; then run mkdir dist; fi
  run cp "$OUT/$WIN_ZIP" "dist/$WIN_ZIP"
  run git add -- "dist/$WIN_ZIP"
  if (( ! DRY_RUN )) && git diff --cached --quiet; then
    warn "dist/$WIN_ZIP is already committed; tagging the current commit"
  else
    run git commit -q -m "Add Windows build $TAG" ${COMMIT_TRAILERS:+-m "$COMMIT_TRAILERS"}
  fi
}

step_tag() {
  say "Tagging $TAG"
  run git tag -a "$TAG" -m "Bing Dynamic Desktop $TAG"
}

step_push() {
  say "Pushing $BRANCH and $TAG"
  retry run git push --atomic origin "$BRANCH" "refs/tags/$TAG"
}

step_release() {
  say "Creating the GitHub release"
  local args=(api "repos/$REPO/releases" -f "tag_name=$TAG" -f "name=Bing Dynamic Desktop $TAG"
    -F "body=@$NOTES_FILE" -F draft=false -F prerelease=false -f make_latest=true --jq .id)
  if (( DRY_RUN )); then
    run gh "${args[@]}"
    RELEASE_ID=${RELEASE_ID:-RELEASE_ID}
    return
  fi
  if ! RELEASE_ID=$(retry gh "${args[@]}"); then
    # The release may have been made even though the answer got lost.
    RELEASE_ID=$(gh api "repos/$REPO/releases/tags/$TAG" --jq .id 2>/dev/null) || die "couldn't create the release"
    warn "GitHub already had a release for $TAG; adding the zips to it"
  fi
  [[ "$RELEASE_ID" =~ ^[0-9]+$ ]] || die "unexpected release id from GitHub: $RELEASE_ID"
  info "release id $RELEASE_ID"
}

step_upload() {
  local z name
  for z in "${ZIPS[@]}"; do
    name=$(basename "$z")
    say "Uploading $name"
    retry run gh api --method POST -H "Content-Type: application/zip" \
      "https://uploads.github.com/repos/$REPO/releases/$RELEASE_ID/assets?name=$name" \
      --input "$z" --jq '.name + ": " + .state'
  done
}

step_verify() {
  say "Checking that GitHub's latest release is $TAG with the zips"
  local z name got line state digest size tries=0
  local jq='.tag_name, (.assets[] | .name + " " + .state + " " + (.digest // "-") + " " + (.size | tostring))'
  if (( DRY_RUN )); then
    run gh api "repos/$REPO/releases/latest" --jq "$jq"
    for z in "${ZIPS[@]}"; do
      info "expect: $(basename "$z") uploaded sha256:$(sha256_of "$z") $(size_of "$z")"
    done
    return
  fi
  while true; do
    if got=$(gh api "repos/$REPO/releases/latest" --jq "$jq") && [[ "$(head -n 1 <<<"$got")" == "$TAG" ]]; then
      break
    fi
    tries=$((tries + 1))
    (( tries < 5 )) || die "GitHub's latest release still isn't $TAG"
    sleep 3
  done
  for z in "${ZIPS[@]}"; do
    name=$(basename "$z")
    line=$(grep -F "$name " <<<"$got") || die "$name is missing from the release"
    read -r _ state digest size <<<"$line"
    [[ "$state" == uploaded ]] || die "$name is $state on GitHub, not uploaded"
    [[ "$size" == "$(size_of "$z")" ]] || die "$name is $size bytes on GitHub, $(size_of "$z") here"
    if [[ "$digest" == - ]]; then
      warn "GitHub shows no digest for $name, so the updater can't check its download"
    elif [[ "$digest" != "sha256:$(sha256_of "$z")" ]]; then
      die "$name's digest on GitHub ($digest) doesn't match the zip here"
    fi
    info "ok: $name ($digest)"
  done
}

STEPS=(commit tag push release upload verify)

on_exit() {
  local rc=$? s left=0
  if (( rc != 0 )) && [[ -n "$CURRENT" ]] && (( ! DRY_RUN )); then
    printf '\nThe release stopped at "%s" (done:%s). Once the problem is fixed, the rest is:\n' \
      "$CURRENT" "${DONE:- nothing}" >&2
    DRY_RUN=1
    for s in "${STEPS[@]}"; do
      if [[ "$s" == "$CURRENT" ]]; then left=1; fi
      if (( left )); then "step_$s" >&2 || true; fi
    done
  fi
  rm -rf "$WORK"
}
trap on_exit EXIT

# ---------------------------------------------------------------------------------------------

if (( DRY_RUN )); then printf 'Dry run: nothing will be committed, tagged, pushed or published.\n'; fi
check_tools
check_repo
check_github
make_notes
build
package
confirm
for step in "${STEPS[@]}"; do
  CURRENT=$step
  "step_$step"
  DONE+=" $step"
done
CURRENT=""

if (( DRY_RUN )); then
  if (( PROBLEMS )); then
    printf '\nDry run finished with %d problem(s) (marked PROBLEM above); a real release would stop at the first.\n' "$PROBLEMS"
    exit 1
  fi
  printf '\nDry run finished with no problems. Run it again without --dry-run to release %s.\n' "$TAG"
else
  printf '\nReleased %s: https://github.com/%s/releases/tag/%s\n' "$TAG" "$REPO" "$TAG"
  printf 'Installed copies will offer it at their next check.\n'
fi
