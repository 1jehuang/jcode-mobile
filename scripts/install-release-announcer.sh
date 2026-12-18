#!/usr/bin/env bash
# Install from a minimal git archive, independent of the app checkout on the host.
set -euo pipefail
umask 077
cd "$(dirname "$0")"
revision=${1:?Pass the source git archive commit SHA}
[[ $revision =~ ^[0-9a-f]{40}$ ]] || { echo 'Expected full commit SHA' >&2; exit 1; }

root=$HOME/.local/share/jcode-mobile-release-tools
bin=$HOME/.local/bin
units=$HOME/.config/systemd/user
scripts=(asc.py asc_public_beta.py testflight_release.py post_discord_release.py)
dest=$root/$revision/scripts
mkdir -p "$root" "$bin" "$units"
stage=$(mktemp -d "$root/.install.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
mkdir -p "$stage/snapshot/scripts"
install -m 600 "${scripts[@]}" "$stage/snapshot/scripts/"
if [[ ! -e $root/$revision ]]; then
    mv -T "$stage/snapshot" "$root/$revision"
fi
for script in "${scripts[@]}"; do
    cmp "$script" "$dest/$script"
done

# Check dependencies and the owner's existing config without sending anything.
(cd "$dest" && /usr/bin/python3 -B -c 'import asc_public_beta, post_discord_release as d
webhook = d.load_webhook()
if not webhook: raise SystemExit("Missing release webhook")
d.webhook_url(webhook)')
ln -s "$revision" "$stage/current"
mv -Tf "$stage/current" "$root/current"
wrapper() {
    cat > "$stage/$1" <<EOF
#!/bin/sh
exec /usr/bin/python3 -B "\$HOME/.local/share/jcode-mobile-release-tools/current/scripts/$2" "\$@"
EOF
    chmod 700 "$stage/$1"
    mv -Tf "$stage/$1" "$bin/$1"
}
wrapper jcode-mobile-public-beta asc_public_beta.py
wrapper jcode-mobile-release-notes testflight_release.py
install -m 600 systemd/jcode-mobile-discord.{service,timer} "$units/"
systemctl --user daemon-reload
systemctl --user enable --now jcode-mobile-discord.timer
systemctl --user is-active jcode-mobile-discord.timer
