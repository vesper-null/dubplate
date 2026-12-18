# dubplate on a home server: the static Linux build, ffmpeg, nothing else (DEVELOPMENT.md,
# "dubplate in Docker"). GitHub Actions builds it from each release's Linux build and pushes it
# to ghcr.io/vesper-null/dubplate. By hand, with that build in a folder of its own:
#   docker build -f Dockerfile -t dubplate <folder with dubplate-linux-x86_64>
FROM alpine:3.22

RUN apk add --no-cache ffmpeg tzdata ca-certificates \
 && mkdir -p /config /cache /music \
 && chown 1000:1000 /config /cache

COPY --chmod=755 dubplate-linux-x86_64 /usr/local/bin/dubplate

# DUBPLATE_DOCKER: updates come as a new image, formatting a stick stays in the desktop app, and
#   the server's own browser (through Docker's gateway) counts as "this computer"
# DUBPLATE_DATA: what you rely on (settings, sets, stick backups): a folder the backup includes
# DUBPLATE_CACHE: what can be made again (song list, analysis, waveforms, converted copies)
# DUBPLATE_MUSIC: the music folder. Mount it at the SAME path as on the server and set this to
#   that path, so songs saved by path (sets, sticks, Navidrome, slskd) still match
# DUBPLATE_STICKS: the folder the server's sticks appear in (/media/<you>), mounted with
#   bind propagation rslave so sticks plugged in later show up
ENV DUBPLATE_DOCKER=1 \
    DUBPLATE_DATA=/config \
    DUBPLATE_CACHE=/cache \
    DUBPLATE_MUSIC=/music \
    HOME=/config

LABEL org.opencontainers.image.source="https://github.com/vesper-null/dubplate" \
      org.opencontainers.image.description="dubplate on a home server" \
      org.opencontainers.image.licenses="AGPL-3.0-or-later"

USER 1000:1000
EXPOSE 8765
ENTRYPOINT ["dubplate"]
CMD ["serve", "--host", "0.0.0.0", "--no-browser"]
