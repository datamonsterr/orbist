# Dedicated Linux worker

Use a fresh, trusted systemd host under your control, with Bash, GNU coreutils,
jq, getent, useradd and curl. Use a trusted console. If the CLI is missing,
the helper downloads and runs the [official installer](https://tailscale.com/install.sh)
as root. Tailscale stores device identity locally and no public
SSH configuration changes are performed. Under [N02.6](product.md#n02), Tailscale membership alone conveys no Orbist trust: the home must still authorize the computer under an explicit profile (`Personal`, `Worker`, or `Restricted`) before it receives work or data.

**Anyone with root access, including the seller, can read your code and
credentials.** If the seller retains access, use only non-sensitive workloads
and keep private credentials off the worker.

## Configure the existing tailnet first

Merge this [access policy](https://tailscale.com/docs/features/tailscale-ssh)
into your tailnet before enrollment. Assign `tag:controller` only to the
trusted controller. Restrict who can assign either tag. Tagging a device
replaces its user identity and can change its existing access.

```json
{
  "tagOwners": {
    "tag:controller": ["autogroup:admin"],
    "tag:worker": ["autogroup:admin"]
  },
  "grants": [
    {"src": ["tag:controller"], "dst": ["tag:worker"], "ip": ["tcp:22"]}
  ],
  "ssh": [
    {"action": "accept", "src": ["tag:controller"], "dst": ["tag:worker"], "users": ["coder"]}
  ]
}
```

Permissions add up. Remove broad defaults and overlapping ACLs, grants and
SSH rules. Verify other devices, ports and root login are denied. Anyone
controlling a controller can run code as coder and read its repositories and
credentials. Keep secrets, privileged sockets and sudo rights away from coder.
Audit existing OpenSSH access separately, including rules applying to new users.

## Enroll and remove

Create a short-lived, one-off [auth key](https://tailscale.com/docs/features/access-control/auth-keys)
in this tailnet with only `tag:worker`. Check the issuing tailnet yourself.
Run `sudo scripts/install-tailscale-worker` and paste at the hidden prompt,
or pipe a secret manager's output directly to the script as root. Avoid
command arguments, shell history and recorded sessions. Approve the node
promptly in Machines if required. From the controller, verify the device
address and identity and use the printed SSH command.

Failures may leave partial setup. Inspect `tailscale status`, Machines and
the local account before rebuilding. To revoke, disable SSH with
`sudo tailscale set --ssh=false`, run `sudo tailscale logout` if reachable,
and remove the device in Machines. Revoke any unused key separately.
Key expiry or revocation alone leaves enrolled devices authorized.
Rotate exposed credentials and remove worker data securely.
