#!/bin/sh
# Installs the rhyper guest agent as a service: systemd (rhyper-agent.service) or OpenRC (/etc/init.d/rhyper-agent).
# Run as root from the folder holding rhyper-agent, agent.pub and the service files (the rhyper agent media, an SSH
# copy, or an installer's chroot of the new system: then the service is only enabled, not started).
set -e
d=$(cd "$(dirname "$0")" && pwd)
# whoever can replace agent.pub can run commands as root: root only
put() { cp "$1" "$2.new"; chown root:root "$2.new"; chmod "$3" "$2.new"; mv -f "$2.new" "$2"; }
mkdir -p /etc/rhyper /usr/local/bin
chown root:root /etc/rhyper
chmod 0755 /etc/rhyper
put "$d/agent.pub" /etc/rhyper/agent.pub 0644
booted=; [ -d /run/systemd/system ] && ! systemd-detect-virt -q --chroot 2>/dev/null && booted=1
if command -v systemctl >/dev/null; then
  [ -n "$booted" ] && systemctl stop rhyper-agent.service 2>/dev/null || true
  put "$d/rhyper-agent" /usr/local/bin/rhyper-agent 0755
  put "$d/rhyper-agent.service" /etc/systemd/system/rhyper-agent.service 0644
  command -v restorecon >/dev/null && restorecon -R /etc/rhyper /usr/local/bin/rhyper-agent /etc/systemd/system/rhyper-agent.service || true
  if [ -n "$booted" ]; then
    systemctl daemon-reload
    systemctl enable --now rhyper-agent.service
  else
    systemctl enable rhyper-agent.service
  fi
elif command -v rc-update >/dev/null; then
  rc-service rhyper-agent stop 2>/dev/null || true
  put "$d/rhyper-agent" /usr/local/bin/rhyper-agent 0755
  put "$d/rhyper-agent.openrc" /etc/init.d/rhyper-agent 0755
  command -v restorecon >/dev/null && restorecon -R /etc/rhyper /usr/local/bin/rhyper-agent /etc/init.d/rhyper-agent || true
  # the agent owns COM2: Alpine's inittab runs a getty on ttyS1 that would steal it
  if [ -f /etc/inittab ] && grep -q '^ttyS1::' /etc/inittab; then
    sed -i '/^ttyS1::/s/^/#/' /etc/inittab
    [ -f /run/openrc/softlevel ] && kill -HUP 1 2>/dev/null || true
    [ -f /run/openrc/softlevel ] && pkill -f 'getty.*ttyS1' 2>/dev/null || true
  fi
  rc-update add rhyper-agent default
  # started only on a booted system, not from an installer's chroot
  if [ -f /run/openrc/softlevel ]; then rc-service rhyper-agent start; fi
else
  echo "neither systemd nor OpenRC found" >&2; exit 1
fi
echo "rhyper guest agent installed"
