#!/bin/sh
# Installs the rhyper guest agent as the systemd service rhyper-agent.service. Run as root from the folder
# holding rhyper-agent, agent.pub and rhyper-agent.service (the rhyper agent media or an SSH copy).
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
systemctl stop rhyper-agent.service 2>/dev/null || true
cp "$d/rhyper-agent" /usr/local/bin/rhyper-agent
chmod 0755 /usr/local/bin/rhyper-agent
cp "$d/rhyper-agent.service" /etc/systemd/system/rhyper-agent.service
chmod 0644 /etc/systemd/system/rhyper-agent.service
systemctl daemon-reload
systemctl enable --now rhyper-agent.service
echo "rhyper guest agent installed and running"
