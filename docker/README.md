# Lasercraft in a browser

The container runs the desktop app on a private display and shows it in a web
page. The app keeps its project and its laser connection when the page is
closed. There is one session: everyone who opens the page sees and controls the
same window.

```sh
cd docker
mkdir -p data projects                 # must belong to user 1000
(umask 077; echo 'LASERCRAFT_PASSWORD=choose-a-long-one' > .env)   # 12 characters or more
docker compose up -d --build
```

With rootless Podman, run `systemctl --user start podman.socket` once, and the
last line is `podman compose -f compose.yml -f compose.podman.yml up -d --build`.

Open <http://localhost:6080>. The user name is `lasercraft`. The first build
compiles the app: allow 15 minutes and 10 GB of disk.

| Folder | Holds |
| --- | --- |
| `docker/data` | Settings, own materials, the trusted laser and recovery copies |
| `docker/projects` | Projects to open and save (`/projects` in the file dialogs) |

- **Laser:** add it by IP address. Network search does not cross the
  container's network.
- **Start:** the laser still starts only from its own button.
- **Clipboard:** use the box in the tab at the left edge of the page. Text put
  there can be pasted in Lasercraft, and text copied in Lasercraft appears there.
- **Graphics:** drawn by the processor; no graphics card is needed.
- **Stopping:** `docker compose stop` closes the app at once. Unsaved changes
  come back from the recovery copy at the next start, except those of the last
  half minute: save first. It does not stop a job the machine is already
  running. After a restart, reload the page. Closing Lasercraft's own window
  restarts it.

## Password

Whoever opens the page controls Lasercraft, so it always asks for a password.

- There is no default one. Without it Compose refuses to start; with fewer than
  12 characters the container never opens the page, and says why in
  `docker compose logs`. It reads up to 72.
- The whole password counts. VNC's own login stops at 8 characters, so it is not
  used: the screen is on a private socket inside the container, and the web
  server in front of it checks the password.
- Compose hands it over as a file, so `docker inspect` does not show it. It is
  not in the image or the logs, and Lasercraft never sees it.
- To change it, edit `.env` and run
  `docker compose up -d --force-recreate lasercraft`. Every open page must then
  log in again.
- Without Compose, set `LASERCRAFT_PASSWORD_FILE` to a file you mount.
  `LASERCRAFT_PASSWORD` works too, but `docker inspect` then shows it.

It does not limit the number of tries. The password protects the page, not the
laser: a job still starts only from the machine's own button.

## From another computer

The page itself is plain HTTP, open to this computer only. **Do not** change its
address to share it: the password would cross the network unencrypted. Add the
HTTPS proxy:

```sh
export LASERCRAFT_SITE=lasercraft.home       # the name other computers use
export LASERCRAFT_ADDRESS=192.168.1.20       # this computer's own address
docker compose -f compose.yml -f compose.https.yml up -d
```

- The name must lead to this computer: add it to your router's DNS or to the
  other computer's hosts file. Then open `https://lasercraft.home`.
- The certificate comes from Caddy's own authority. Install
  `docker/https/caddy/pki/authorities/local/root.crt` on the other computer, or
  its browser warns.
- Use another port with `LASERCRAFT_PORT=8443`; rootless Podman needs it, as it
  cannot open port 443.
- Already have a proxy? Send it to port 6080 and keep the original `Host`
  header: the screen is refused to pages from another address.

Keep it on your local network or behind a VPN such as WireGuard or Tailscale.
Never open it to the internet with a port on your router.

## Without a laser

```sh
docker compose --profile simulator up -d --build
docker compose exec simulator hostname -i     # the address to add in Lasercraft
```
