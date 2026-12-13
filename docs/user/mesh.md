# The mesh: your devices on a private network

**Status:** in progress. Fusion signs the certificates and runs the tunnel itself, as the lighthouse (built);
relaying between devices and links between Fusion machines are planned (ADR-080).

The mesh is a private network for your phones, laptops and other Fusion machines, compatible with
[Nebula](https://github.com/slackhq/nebula). Fusion is its certificate authority: it decides who is in, and a lost
phone is shut out in one click. It works through home routers without opening ports to the internet, as long as one
machine can be reached (the lighthouse).

## Turn it on

Settings › Mesh › **Take part in the mesh**, or `fusion mesh on`. The first time, Fusion makes its certificate
authority (kept with your other secrets) and gives this machine the address 10.73.0.1. Nothing is made until then.

## Add a phone

1. In **Mobile Nebula**, add a site (name it Fusion), open **Certificate** and choose **Share public key**.
2. In Fusion, Settings › Mesh, type a name, paste the key and press **Add device** (Enter works).
3. Back in Mobile Nebula: **Certificate › QR Code**, scan the certificate code; **CA › QR Code**, scan the CA code.
4. Under **Hosts**, add 10.73.0.1 as a lighthouse at the address Fusion shows. Save and turn the site on.

Leave the key empty and Fusion makes one for the phone instead: import it with **Show/Import Private Key**. It is
shown once and Fusion doesn't keep it.

## Add a laptop or another machine

Add it as a *Laptop* (or *Fusion machine*), then **Download Nebula config** and run `sudo nebula -config
fusion-mesh.yml` there. From the command line:

```sh
fusion mesh add "Work laptop" --kind laptop --config fusion-mesh.yml
```

## Reaching your devices from outside home

Under **Reaching this machine**, give the address devices use from outside, as `host:port` (a forwarded UDP port, 4242
by default). Without one, devices are told the address you opened Fusion at, which works at home.

## Open Fusion from a device

While the mesh is on, Fusion is on it at 10.73.0.1: nothing else to install or run on this machine. On a connected
phone or laptop, open `http://10.73.0.1:8765` (the web app's port; the API's port works too). Settings › Mesh says
whether the tunnel is running and which devices are connected, with the address each was last seen at. Pings to
10.73.0.1 are answered.

Fusion listens on UDP port 4242 (change it under **Reaching this machine**). A device on the mesh is trusted like this
machine's own browser, so add only your own devices.

## Revoke, restore, renew

- **Revoke** a lost device: every certificate it was given goes on the blocklist, and its tunnel to Fusion is closed
  within seconds. **Undo** (or **Restore**) takes it back off.
- Phones' and laptops' certificates last a year; **Renew** signs a new one to scan. Fusion machines' last 30 days
  and renew by themselves.

## Commands

```sh
fusion mesh                     # on or off, the CA, every device
fusion mesh on | off
fusion mesh add NAME [--kind phone|laptop|fusion] [--key FILE] [--config FILE]
fusion mesh show ID [--config FILE]
fusion mesh revoke ID | restore ID | renew ID | remove ID
fusion mesh set --public home.example.com:4242 [--port 4242]
```

Agents read the mesh with the MCP tool `mesh_status`, and change it through `/api/mesh`.

## What's planned

- **Relaying**: a device that can't reach another directly going through Fusion (configs already name Fusion as the
  relay; until it serves, devices try directly).
- **Fusion to Fusion**: this machine starting tunnels to your other Fusion machines.
- IPv6 inside the mesh and on Fusion's UDP port.
