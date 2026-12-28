# The mesh: your devices on a private network

**Status:** built, not yet verified on real devices. Fusion signs the certificates and runs the tunnel itself, as the
lighthouse and the relay; your other Fusion machines join its mesh by themselves (ADR-080, ADR-102). Tested against
real Nebula 1.10.

The mesh is a private network for your phones, laptops and other Fusion machines, compatible with
[Nebula](https://github.com/slackhq/nebula). Fusion is its certificate authority: it decides who is in, and a lost
phone is shut out in one click. It works through home routers without opening ports to the internet, as long as one
machine can be reached (the lighthouse).

## Turn it on

Settings › Mesh › **Take part in the mesh**, or `fusion mesh on`. The first time, Fusion makes its certificate
authority (kept with your other secrets) and gives this machine the address 10.73.0.1. Nothing is made until then.

## Add a phone (one QR)

This is the quick way. It needs the phone and this computer on the same home network.

![Settings › Mesh after Add a phone: one QR that works once, for ten minutes, and the three steps on the phone](../screenshots/brochure/phone.jpg)

1. Settings › Mesh › **Add a phone**. This turns the mesh on if it is off, names the phone (Phone, Phone 2, ...; rename
   it later) and shows one QR code with its link.
2. Scan the QR with the phone's camera. A small page opens on the phone.
3. Tap **Get Mobile Nebula** and install it. You need Mobile Nebula 0.8.1 or newer (it added **Add site › From file**).
4. Tap **Download Fusion site**. The phone saves `fusion.yml` (iOS asks Download once).
5. In Mobile Nebula, tap **+**, then **From file**, and pick `fusion.yml`.
6. Type a name, such as Fusion. Mobile Nebula leaves the name empty and won't save without one.
7. Save, turn the site on, and allow the VPN when the phone asks.

Settings › Mesh then shows *Phone joined*, and the phone is in the device list. Revoke it there in one click.

What happens behind it:

- The link is `http://<this computer's home-network address>:<port>/join/<token>`. Fusion opens a small separate
  listener on a random port, on all network interfaces, only while the link is live. The web app still listens where
  it did (127.0.0.1 by default).
- Fusion makes the phone's private key and certificate only when `fusion.yml` is downloaded. The file holds the
  certificate, the CA, the private key and the lighthouse (this computer's home address on the mesh port, or the public
  addresses set under **Reaching this machine**). Fusion does not keep the key.
- The link works once and for 10 minutes. After the download, after 10 minutes, or when you press **Cancel** or make a
  new link, it stops working and the listener closes.
- The page and the file go over plain HTTP on your home network, because the phone can't trust Fusion's certificate
  yet. Someone on the same Wi-Fi who can see the traffic or the QR in those 10 minutes could take the key first. On a
  network you don't trust (a café, a hotel), use the way below. If Settings › Mesh shows a phone joined that you didn't
  add, revoke it.
- If the desktop app's firewall is on, macOS may ask once to allow incoming connections. Allow it.

**Not yet tried on a real phone.** It was built against Mobile Nebula's source (its site import reads the inline
private key; DefinedNet/mobile_nebula PR #352, v0.8.1).

For agents: `POST /api/mesh/phone` (optional `name`) starts a link and returns its name, url, QR (SVG), expiry and
state; `GET /api/mesh/phone` returns the state (`none`, `waiting`, `joined`, `expired` or `cancelled`) and, once
joined, the device; `DELETE /api/mesh/phone` cancels it.

## Keep the key on the phone

This way the phone's private key never leaves it. It takes about 4 more steps, and works on any network.

1. In **Mobile Nebula**, add a site (name it Fusion), open **Certificate** and choose **Share public key**.
2. In Fusion, Settings › Mesh, type a name, paste the key and press **Add device** (Enter works).
3. Back in Mobile Nebula: **Certificate › QR Code**, scan the certificate code; **CA › QR Code**, scan the CA code.
4. Under **Hosts**, add 10.73.0.1 as a lighthouse at the address Fusion shows. Save and turn the site on.

These steps are under the device form in Settings › Mesh. Leave the key empty and Fusion makes one for the phone
instead: import it with **Show/Import Private Key**. It is shown once and Fusion doesn't keep it.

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
10.73.0.1 are answered. Sign in with the same link or token as on this machine: Fusion answers its mesh
address as it answers localhost (any other name is still refused, so DNS rebinding can't use it).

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

## Your other Fusion machines join by themselves

Fusion runs the mesh for you (ADR-102). When this machine (the one with the mesh on, the *hub*) and a compute node you
added in **Nodes** talk, the node joins the hub's mesh as a *Fusion machine*: its own key, a certificate the hub signs,
the hub as its lighthouse. Nothing to scan or copy. After that:

- the nodes link, and sandboxes you run on a node, use the node's mesh address first, then its private one;
- certificates come due and are renewed the next time the two talk, and a node hears about revoked devices the same
  way;
- revoking a node in the hub's Settings › Mesh makes it leave; it stays out until you **Restore** it.

You can still do it by hand:

- On the hub: turn off **Fusion machines linked in Nodes join this mesh by themselves**, and add a machine with **Add a
  device** as before.
- On a node: Settings › Mesh shows *This machine is on …'s mesh*; **Leave** takes it off and stops it joining again
  until you turn **Join a linked Fusion machine's mesh by itself** back on.

A machine that runs its own mesh doesn't join another, and a node on one hub's mesh doesn't move to another's quietly.

## Relaying

When two devices can't reach each other directly (both behind strict routers), Fusion carries their tunnel: the
lighthouse tells each device to use Fusion as a relay, as Nebula does. The traffic stays end-to-end encrypted between
the two devices; Fusion only forwards it. Settings › Mesh lists the relays it carries. Fusion machines that joined a
hub don't relay for others.

## IPv6

Fusion's UDP port takes IPv6 as well as IPv4, so devices reach it at either.

Addresses *inside* the mesh are IPv4 (10.73.0.0/16). Turn on **IPv6 addresses inside the mesh too** in Settings › Mesh
to give each machine an IPv6 address as well. It ends with the IPv4 one: `10.73.0.2` is also `fd…::a49:2`, and Fusion
opens at `http://[fd…::a49:1]:8765`. This machine has its address at once, other Fusion machines when their certificate
renews by itself, and a phone or laptop when you renew it and it scans the new one. Leave it off if a device has IPv6
turned off, because Nebula doesn't start there with an IPv6 address. A mesh made before Fusion had this stays IPv4 until
you reset it.

## What's planned

- Fusion machines on the mesh leasing work from one queue.
