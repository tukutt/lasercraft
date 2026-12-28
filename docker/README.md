# Lasercraft in a browser

The container runs the desktop app on a private display and shows it in a web
page. The app keeps its project and its laser connection when the page is
closed. There is one session: everyone who opens the page sees and controls the
same window.

```sh
cd docker
mkdir -p data projects                 # must belong to user 1000
echo 'LASERCRAFT_PASSWORD=choose-a-long-one' > .env && chmod 600 .env
docker compose up -d --build
```

With rootless Podman the last line is
`podman compose -f compose.yml -f compose.podman.yml up -d --build`.

Open <http://localhost:6080>. The user name is `lasercraft`. The first build
compiles the app: allow 15 minutes and 10 GB of disk.

| Folder | Holds |
| --- | --- |
| `docker/data` | Settings, own materials, the trusted laser and recovery copies |
| `docker/projects` | Projects to open and save (`/projects` in the file dialogs) |

- **Laser:** add it by IP address. Network search does not cross the
  container's network.
- **Start:** the laser still starts only from its own button.
- **Password:** 12 to 72 characters; the container does not start without one.
- **Clipboard:** use the box in the tab at the left edge of the page. Text put
  there can be pasted in Lasercraft, and text copied in Lasercraft appears there.
- **Graphics:** drawn by the processor; no graphics card is needed.
- **Stopping:** `docker compose stop` closes the app at once. Unsaved changes
  come back from the recovery copy at the next start, except those of the last
  half minute: save first. It does not stop a job the machine is already
  running. After a restart, reload the page. Closing Lasercraft's own window
  restarts it.

## Without a laser

```sh
docker compose --profile simulator up -d --build
docker compose exec simulator hostname -i     # the address to add in Lasercraft
```
