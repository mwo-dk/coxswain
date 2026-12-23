#!/usr/bin/env bash
# Run a command as user "demo" with a throwaway home, for screenshots that show nothing
# personal. The real /home, /tmp, /mnt and /run are hidden, the host name is "demo", the
# environment is cleared, and the network is the sandbox's own (a loopback only): no service on
# the host's localhost (a model server, a database) can show in a picture, and no name is looked
# up. Of the user's runtime folder only the Wayland socket is there (and podman-relay.sock, when
# it is there): no session bus, podman, pipewire or ssh agent. With /run hidden, no system bus
# or container socket either. podman and docker cannot run in it. Needs bubblewrap (bwrap) and a
# release build.
#
#   docs/screenshots/sandbox.sh coxswain-gui
#   docs/screenshots/sandbox.sh alacritty -o font.normal.family="MesloLGM Nerd Font Mono" -e coxswain
#   SANDBOX_ARGS="--ro-bind power /sys/class/power_supply" docs/screenshots/sandbox.sh coxswain-gui    # extra bwrap arguments
#   SANDBOX_NET=host docs/screenshots/sandbox.sh coxswain-gui    # the host's network, for a picture that needs a server
#
# With SANDBOX_NET=host every service on the host's localhost answers again, and the system bus
# is there too (the desktop app needs it then): pass a stand-in /etc/hosts and
# /etc/nsswitch.conf through SANDBOX_ARGS so that the name localhost leads nowhere.
# SANDBOX_OWN_RUNTIME=1 (cap.py) says XDG_RUNTIME_DIR is a folder of the caller's own, holding
# nothing of the user's, and binds it whole.
set -euo pipefail
repo="$(cd "$(dirname "$0")/../.." && pwd)"
demo="${DEMO_HOME:-${XDG_RUNTIME_DIR:-/tmp}/coxswain-demo-home}"
[ -d "$demo" ] || "$repo/docs/screenshots/demo-home.sh" "$demo"

# No containers in here: a podman run in the sandbox (a preview's tool, Settings listing the
# images) starts its pause process in the sandbox's namespaces and points the user's rootless
# podman at it. Every podman and docker on the PATH is covered with an empty file.
# For a screen that needs a container tool, podman-relay.py runs podman outside the sandbox.
no_containers=()
for b in $(type -ap podman docker 2>/dev/null) /usr/bin/podman /usr/bin/docker; do
  [ -e "$b" ] && no_containers+=(--ro-bind /dev/null "$(readlink -f "$b")")
done

# A network of its own, unless SANDBOX_NET=host. /run is hidden below, systemd-resolved's
# socket with it, so no name lookup leaves the machine. With the host's network, its name lookups
# and the system bus are bound back: without the bus the desktop app never opened its window.
net=(--unshare-net)
if [ "${SANDBOX_NET:-}" = host ]; then
  net=()
  for d in /run/systemd/resolve /run/dbus; do
    [ -d "$d" ] && net+=(--ro-bind "$d" "$d")
  done
fi

# The runtime folder: an empty one, with only the Wayland socket (and the podman relay's) bound
# in, unless it is the caller's own (cap.py's).
runtime=(--bind "$XDG_RUNTIME_DIR" "$XDG_RUNTIME_DIR")
if [ "${SANDBOX_OWN_RUNTIME:-}" != 1 ]; then
  runtime=(--perms 0700 --dir "$XDG_RUNTIME_DIR")
  wl="${WAYLAND_DISPLAY:-}"
  [ -n "$wl" ] && [ "${wl#/}" = "$wl" ] && wl="$XDG_RUNTIME_DIR/$wl"
  for sock in "$wl" "$XDG_RUNTIME_DIR/podman-relay.sock"; do
    [ -n "$sock" ] && [ -S "$sock" ] && runtime+=(--bind "$sock" "$sock")
  done
fi

# The same letters on every machine. The desktop app's default fonts start with ones that one
# machine has installed and the next has not (Inter for the text, JetBrains Mono and Cascadia
# Code for code, two Nerd Fonts for the icons), so its pictures differed between two otherwise
# alike machines in every proportional letter. Inside the sandbox fontconfig hides those
# families, so the letters come from the fallbacks after them (system-ui, the system's own
# interface font, and MesloLGS Nerd Font), as in the pictures in docs/. Machines with different
# interface fonts still differ; other variants of those families (Inter Tight, JetBrains Mono
# NL) are not hidden.
exec 3<<'EOF'
<?xml version="1.0"?>
<!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">
<fontconfig>
  <include ignore_missing="yes">/etc/fonts/fonts.conf</include>
  <selectfont>
    <rejectfont>
      <pattern><patelt name="family"><string>Inter</string></patelt></pattern>
      <pattern><patelt name="family"><string>Inter Variable</string></patelt></pattern>
      <pattern><patelt name="family"><string>Inter Display</string></patelt></pattern>
      <pattern><patelt name="family"><string>JetBrains Mono</string></patelt></pattern>
      <pattern><patelt name="family"><string>Cascadia Code</string></patelt></pattern>
      <pattern><patelt name="family"><string>Symbols Nerd Font Mono</string></patelt></pattern>
      <pattern><patelt name="family"><string>JetBrainsMono Nerd Font</string></patelt></pattern>
    </rejectfont>
  </selectfont>
</fontconfig>
EOF

# shellcheck disable=SC2086 # SANDBOX_ARGS is split into arguments on purpose
exec bwrap \
  --ro-bind / / --dev /dev --proc /proc \
  "${no_containers[@]}" \
  --tmpfs /tmp --tmpfs /home --tmpfs /mnt --tmpfs /run --tmpfs /opt \
  --file 3 /tmp/fonts.conf \
  --bind "$demo" /home/demo \
  --ro-bind "$repo/target/release" /opt/coxswain \
  "${runtime[@]}" \
  --unshare-uts --hostname demo \
  "${net[@]}" \
  ${SANDBOX_ARGS:-} \
  --chdir /home/demo \
  --clearenv \
  --setenv HOME /home/demo --setenv USER demo --setenv LOGNAME demo \
  --setenv PATH "/opt/coxswain:/usr/local/bin:/usr/bin:/bin" \
  --setenv LANG "${LANG:-C.UTF-8}" --setenv TERM xterm-256color \
  --setenv FONTCONFIG_FILE /tmp/fonts.conf \
  --setenv XDG_RUNTIME_DIR "$XDG_RUNTIME_DIR" \
  --setenv WAYLAND_DISPLAY "${WAYLAND_DISPLAY:-}" --setenv DISPLAY "${DISPLAY:-}" \
  "$@"
