#!/usr/bin/env bash
# Release Lumen:  npm run release -- 0.2.24
#
# GitHub builds Windows and macOS, but the Android APKs are built and signed
# here: the release workflow only verifies the APKs already attached to the
# draft release (android.yml, `prebuilt`). A tag pushed before that fails the
# Android job, and so does a check that fails only on macOS, which this
# Windows machine cannot run. So this script keeps the order:
#   1. checks like CI: Rust tests and clippy on CI's toolchain, frontend checks
#   2. bumps the version and commits it
#   3. pushes main and starts the CI checks on GitHub (verify.yml: macOS and
#      Windows), which run while
#   4. the APKs are built and signed here, with the version inside each checked
#   5. waits for those checks to pass, then attaches the APKs to the draft
#   6. pushes the tag and waits until the release workflow has published it
# A job GitHub never gives a runner (common for macOS) is rerun by itself, up
# to three times. Run the script again with the same version after any other
# failure: finished steps are skipped and failed jobs of the same commit's
# runs are rerun. When the tag is already on GitHub, it attaches whatever the
# draft still lacks, reruns the failed jobs of that release run and waits.
set -euo pipefail

version="${1:-}"
if ! [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
	echo "Usage: npm run release -- 0.2.24" >&2
	exit 1
fi
tag="v$version"
root="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$root"
out="release/android"
apk_names=(Lumen-arm.apk Lumen-arm64.apk Lumen-x86_64.apk Lumen-universal.apk)

step() { printf '\n==> %s\n' "$*"; }
fail() {
	echo "release: $*" >&2
	exit 1
}
# api.github.com sometimes times out from here; retry before giving up.
retry() {
	local attempt
	for attempt in 1 2 3 4 5; do
		"$@" && return 0
		echo "attempt $attempt failed: $*" >&2
		sleep $((attempt * 5))
	done
	return 1
}

# Build (or reuse) signed APKs of the checked-out commit in release/android.
signed_apks() {
	step "Signed APKs"
	. android/scripts/env.sh
	local tools apksigner apk
	tools="$(ls -d "$ANDROID_HOME"/build-tools/* 2>/dev/null | sort -V | tail -1)"
	[ -n "$tools" ] || fail "Android build-tools not found under $ANDROID_HOME"
	# apksigner is a .bat on Windows.
	apksigner="$(ls "$tools"/apksigner* | head -1)"
	apks_match() {
		local name
		for name in "${apk_names[@]}"; do
			[ -s "$out/$name" ] || return 1
			"$tools/aapt" dump badging "$out/$name" 2>/dev/null |
				grep -qF "versionName='$version'" || return 1
		done
		(cd "$out" && sha256sum --check --quiet SHA256SUMS.txt) || return 1
	}
	if apks_match; then
		echo "release/android already holds $version APKs"
	else
		npm run android:build
		if ls "$out"/*-unsigned.apk >/dev/null 2>&1; then
			fail "the APKs are unsigned: android/keystore.properties is missing"
		fi
		apks_match || fail "the built APKs do not carry version $version"
	fi
	for apk in "${apk_names[@]}"; do
		"$apksigner" verify "$out/$apk"
		"$tools/zipalign" -c -P 16 4 "$out/$apk"
	done
	assets=()
	for apk in "${apk_names[@]}"; do assets+=("$out/$apk"); done
	assets+=("$out/SHA256SUMS.txt")
}

runs_url="https://github.com/Sincopa/lumen-ray/actions/runs"

# The latest run of workflow $1 on branch or tag $2 for commit $3, if any.
# The branch is matched here: `gh run list --branch` leaves out runs GitHub
# started minutes ago, so a fresh dispatch looked like it never appeared.
find_run() {
	retry gh run list --workflow "$1" --limit 30 --json databaseId,headSha,headBranch \
		--jq ".[] | select(.headSha == \"$3\" and .headBranch == \"$2\") | .databaseId" | head -1
}

# Wait up to two minutes for that run to appear; prints its id.
await_run() {
	local run attempt
	for attempt in $(seq 1 24); do
		run="$(find_run "$@")"
		[ -n "$run" ] && break
		sleep 5
	done
	[ -n "$run" ] || fail "no $1 run of $3 appeared on GitHub"
	echo "$run"
}

run_state() {
	retry gh run view "$1" --json status,conclusion --jq '"\(.status) \(.conclusion)"'
}

# Rerun the failed jobs of run $1 and wait until it shows as running again:
# the old conclusion lingers for a moment after a rerun starts.
rerun_failed() {
	local attempt
	retry gh run rerun "$1" --failed >/dev/null
	for attempt in $(seq 1 24); do
		sleep 5
		[ "$(retry gh run view "$1" --json status --jq .status)" != completed ] && return 0
	done
}

# Wait for run $1 to pass. A job GitHub never gave a runner ("not acquired",
# common for macOS) ends cancelled without a single step, inside a failed run;
# such jobs are rerun up to three times. Returns 1 for any other failure.
wait_run() {
	local run=$1 state reruns=0 unstarted
	while :; do
		state="$(run_state "$run")"
		case "$state" in
		"completed success") return 0 ;;
		"completed failure")
			unstarted="$(retry gh run view "$run" --json jobs --jq '[.jobs[]
				| select(.conclusion != "success" and .conclusion != "skipped")]
				| all(.conclusion == "cancelled" and (.steps | length) == 0)')"
			[ "$unstarted" = true ] && [ "$reruns" -lt 3 ] || return 1
			reruns=$((reruns + 1))
			echo "GitHub did not start a job (no runner): rerun $reruns of 3"
			rerun_failed "$run"
			;;
		completed*) return 1 ;;
		*) sleep 30 ;;
		esac
	done
}

# Start (or reuse, or rerun) the CI checks of HEAD on GitHub; sets verify_id.
start_verify() {
	step "CI checks on GitHub (macOS and Windows)"
	local sha
	sha="$(git rev-parse HEAD)"
	verify_id="$(find_run verify.yml main "$sha")"
	if [ -z "$verify_id" ]; then
		retry gh workflow run verify.yml --ref main >/dev/null
		verify_id="$(await_run verify.yml main "$sha")"
	else
		case "$(run_state "$verify_id")" in
		"completed success") ;;
		completed*) rerun_failed "$verify_id" ;;
		esac
	fi
	echo "$runs_url/$verify_id"
}

# Stop the release unless the run start_verify chose passed.
wait_verify() {
	step "Waiting for the CI checks"
	wait_run "$verify_id" || fail "CI checks failed: $runs_url/$verify_id"
	echo "passed"
}

# Wait for the release run of $tag at commit $1 to build and publish.
wait_release() {
	step "Waiting for the release run of $tag"
	local run
	run="$(await_run release.yml "$tag" "$1")"
	echo "$runs_url/$run"
	wait_run "$run" || fail "the release run failed: $runs_url/$run
Fix it, then run 'npm run release -- $version' again to rerun the failed jobs."
	echo "Published: https://github.com/Sincopa/lumen-ray/releases/tag/$tag"
}

step "Preconditions"
command -v gh >/dev/null || fail "GitHub CLI (gh) is required"
retry gh auth status >/dev/null 2>&1 || fail "gh is not signed in"
retry git fetch --quiet origin main --tags

if [ -n "$(retry git ls-remote --tags origin "refs/tags/$tag")" ]; then
	step "Finish the release run of $tag"
	[ "$(retry gh release view "$tag" --json isDraft --jq .isDraft)" = true ] ||
		fail "$tag is already published"
	attached="$(retry gh release view "$tag" --json assets --jq '.assets[].name')"
	missing=false
	for name in "${apk_names[@]}" SHA256SUMS.txt; do
		grep -qx "$name" <<<"$attached" || missing=true
	done
	if [ "$missing" = true ]; then
		[ -z "$(git status --porcelain)" ] || fail "commit or stash your changes first"
		[ "$(git rev-parse HEAD)" = "$(git rev-parse "$tag^{commit}")" ] ||
			fail "the draft lacks APKs: run 'git checkout $tag', build them there and attach them"
		signed_apks
		retry gh release upload "$tag" "${assets[@]}" --clobber
	fi
	tagged="$(retry git ls-remote origin "refs/tags/$tag^{}" | cut -f1)"
	run="$(find_run release.yml "$tag" "$tagged")"
	[ -n "$run" ] || fail "no release run found for $tag"
	case "$(run_state "$run")" in
	"completed success") ;;
	completed*) rerun_failed "$run" ;;
	esac
	wait_release "$tagged"
	exit 0
fi

[ -z "$(git status --porcelain)" ] || fail "commit or stash your changes first"
[ "$(git rev-parse --abbrev-ref HEAD)" = main ] || fail "switch to main first"
git merge-base --is-ancestor origin/main HEAD || fail "main is behind origin/main: pull first"
toolchain="$(sed -n "s/^ *toolchain: '\([0-9.]*\)'.*/\1/p" .github/workflows/release.yml | head -1)"
[ -n "$toolchain" ] || fail "could not read CI's Rust toolchain from release.yml"
rustup run "$toolchain" cargo clippy --version >/dev/null 2>&1 ||
	fail "install CI's Rust: rustup toolchain install $toolchain --component clippy"

step "Checks like CI (Rust $toolchain)"
cargo "+$toolchain" test --locked --manifest-path src-tauri/Cargo.toml
cargo "+$toolchain" clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets --all-features -- -D warnings
npm run check
npm run lint
npm run format:check

step "Version $version"
if [ "$(node -p "require('./package.json').version")" != "$version" ]; then
	npm run release:version -- "$version"
	git add package.json package-lock.json src-tauri/Cargo.toml src-tauri/Cargo.lock src-tauri/tauri.conf.json
	git commit -m "chore: release $tag"
else
	echo "already at $version"
fi

step "Push main"
retry git push origin main
start_verify
signed_apks
wait_verify

step "Draft release $tag"
# Listing retries only a failed request; `gh release view` also fails for a missing release.
if retry gh release list --limit 30 --json tagName --jq '.[].tagName' | grep -qx "$tag"; then
	retry gh release upload "$tag" "${assets[@]}" --clobber
else
	retry gh release create "$tag" --draft --title "Lumen $tag" \
		--notes "Building release assets." --target "$(git rev-parse HEAD)" "${assets[@]}"
fi

step "Tag $tag"
git rev-parse -q --verify "refs/tags/$tag" >/dev/null || git tag -a "$tag" -m "chore: release $tag"
[ "$(git rev-parse "$tag^{commit}")" = "$(git rev-parse HEAD)" ] || fail "local tag $tag points at another commit"
retry git push origin "$tag"
wait_release "$(git rev-parse HEAD)"
