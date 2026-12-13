#!/bin/sh
# Installs the rhyper guest agent as a service: systemd (rhyper-agent.service) or OpenRC (/etc/init.d/rhyper-agent).
# Run as root from the folder holding rhyper-agent, agent.pub and the service files (the rhyper agent media, an SSH
# copy, or an installer's chroot of the new system: then the service is only enabled, not started).
set -e
d=$(cd "$(dirname "$0")" && pwd)
# whoever can replace agent.pub can run commands as root: root only
mkdir -p /etc/rhyper /usr/local/bin
chown root:root /etc/rhyper
chmod 0755 /etc/rhyper
cp "$d/agent.pub" /etc/rhyper/agent.pub.new
chown root:root /etc/rhyper/agent.pub.new
chmod 0644 /etc/rhyper/agent.pub.new
mv /etc/rhyper/agent.pub.new /etc/rhyper/agent.pub
booted=; [ -d /run/systemd/system ] && ! systemd-detect-virt -q --chroot 2>/dev/null && booted=1
if command -v systemctl >/dev/null; then
  [ -n "$booted" ] && systemctl stop rhyper-agent.service 2>/dev/null || true
  cp "$d/rhyper-agent" /usr/local/bin/rhyper-agent
  chmod 0755 /usr/local/bin/rhyper-agent
  cp "$d/rhyper-agent.service" /etc/systemd/system/rhyper-agent.service
  chmod 0644 /etc/systemd/system/rhyper-agent.service
  if [ -n "$booted" ]; then
    systemctl daemon-reload
    systemctl enable --now rhyper-agent.service
  else
    systemctl enable rhyper-agent.service
  fi
elif command -v rc-update >/dev/null; then
  rc-service rhyper-agent stop 2>/dev/null || true
  cp "$d/rhyper-agent" /usr/local/bin/rhyper-agent
  chmod 0755 /usr/local/bin/rhyper-agent
  cp "$d/rhyper-agent.openrc" /etc/init.d/rhyper-agent
  chmod 0755 /etc/init.d/rhyper-agent
  # the agent owns COM2: Alpine's inittab runs a getty on ttyS1 that would steal it
  [ -f /etc/inittab ] && sed -i '/^ttyS1::/s/^/#/' /etc/inittab
  rc-update add rhyper-agent default
  # started only on a booted system, not from an installer's chroot
  [ -f /run/openrc/softlevel ] && rc-service rhyper-agent start || true
else
  echo "neither systemd nor OpenRC found" >&2; exit 1
fi
echo "rhyper guest agent installed"
