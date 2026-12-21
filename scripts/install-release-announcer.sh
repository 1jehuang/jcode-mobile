#!/usr/bin/env bash
# Install from a minimal git archive, independent of the app checkout on the host.
set -euo pipefail
umask 077
cd "$(dirname "$0")"
revision=${1:?Pass the source git archive commit SHA}
[[ $revision =~ ^[0-9a-f]{40}$ ]] || { echo 'Expected full commit SHA' >&2; exit 1; }
[[ $# == 1 || ( $# == 2 && $2 == --managed-client ) ]] || { echo 'Expected COMMIT [--managed-client]' >&2; exit 1; }

root=$HOME/.local/share/jcode-mobile-release-tools
state=$HOME/.local/share/jcode-mobile/testflight-announcements
bin=$HOME/.local/bin
units=$HOME/.config/systemd/user
scripts=(asc.py asc_public_beta.py testflight_release.py testflight_watch.py post_discord_release.py
         discord_gallery.py discord_media.py)
# A managed workstation remains a client even if the flag is omitted on upgrade.
watcher=false
if [[ ${2:-} != --managed-client && ! -e $state/managed-host ]]; then
    watcher=true
    scripts+=(testflight_external.py)
fi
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
(cd "$dest" && /usr/bin/python3 -B -c 'import asc_public_beta, testflight_watch, post_discord_release as d
webhook = d.load_webhook()
if not webhook: raise SystemExit("Missing release webhook")
d.webhook_url(webhook)')
if $watcher; then
    (cd "$dest" && /usr/bin/python3 -B -c 'import testflight_external')
    # Only the operator may enable or disable the external distribution timer.
    install -m 600 systemd/jcode-mobile-external.{service,timer} "$units/"
elif [[ ${2:-} == --managed-client ]]; then
    [[ -f $HOME/.jcode/cloud/ssh_config ]] || { echo 'Missing managed SSH config' >&2; exit 1; }
    if [[ -e $state/watch ]] || compgen -G "$state/*.pending" >/dev/null; then
        echo 'Cannot switch a watcher or a host with pending announcements to client mode' >&2
        exit 1
    fi
    mkdir -p "$state"
    touch "$state/managed-host"
fi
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
wrapper jcode-mobile-testflight-watch testflight_watch.py
if $watcher; then
    wrapper jcode-mobile-external-beta testflight_external.py
fi
install -m 600 systemd/jcode-mobile-discord.{service,timer} "$units/"
systemctl --user daemon-reload
systemctl --user enable --now jcode-mobile-discord.timer
systemctl --user is-active jcode-mobile-discord.timer
