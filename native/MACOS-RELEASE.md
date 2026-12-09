# Publish the Apple Silicon macOS client

The signing Mac builds the desktop and bundled worker, submits the application and disk image to Apple, staples their tickets and tests both archives. GitHub Actions publishes those same bytes from a draft release after checking the installation report and GitHub's asset digests.

## Build and verify

Use a clean checkout of the intended commit on an Apple Silicon Mac with a logged-in graphical session. The build needs Git, Rust, Python 3, the Apple command-line developer tools, a Developer ID Application signing identity and a working notarytool Keychain profile. The window test uses Python with PyObjC Quartz and the worker test uses Node.js. Keep the signing credentials on the Mac.

```sh
export PI_MAC_SIGN_IDENTITY='Developer ID Application: YOUR NAME (TEAMID)'
export PI_MAC_NOTARY_PROFILE='your-notarytool-profile'
python3 native/build.py --mac-dist

version=$(cargo metadata --no-deps --locked --format-version 1 | jq -r '.packages[] | select(.name == "pi-desktop-native").version')
dist=target/release/dist
report=macos-arm64-verification.json
/usr/bin/python3 native/qa/macos_archive_smoke.py "$dist" --release-version "$version" --output "$dist/$report"
```

The test checks the checksums, arm64 binaries, signatures, stapled tickets and Gatekeeper assessment. It copies the application off the DMG, detaches the volume, starts the installed app and waits for a visible window. It also starts the ZIP copy and exercises the packaged worker against a local model and MCP server.

## Stage and publish

Use a new tag matching `rust-vX.Y.Z-preview.N` for a preview, or `rust-vX.Y.Z` for a stable release. Prepare a Markdown file with the release notes. The commands below stage a preview of the commit that was tested.

```sh
repo=Ricardo-M-L/pi-desktop-rust
tag="rust-v${version}-preview.1"
stem="pi-Desktop-Rust-${version}-arm64"
git tag "$tag" HEAD
git push origin "refs/tags/$tag"
gh release create "$tag" --repo "$repo" --verify-tag --draft --prerelease \
  --title "Pi Desktop Rust ${version} · Apple Silicon preview" --notes-file release-notes.md \
  "$dist/$stem.dmg" "$dist/$stem.zip" "$dist/$stem.sha256" "$dist/$report"

report_sha=$(shasum -a 256 "$dist/$report" | awk '{print $1}')
gh workflow run release.yml --repo "$repo" --ref "$tag" -f verification_sha256="$report_sha"
```

Omit `--prerelease` for a stable release. Tag pushes alone do not publish. The workflow downloads the draft, checks the report against the tag commit, verifies all four asset digests, and publishes the existing draft. A verification failure leaves the draft available for inspection.
