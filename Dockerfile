# syntax=docker/dockerfile:1

# The release workflow replaces this stage with the binaries it has already built.
FROM rust:1.100.1-alpine3.25 AS build
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY . .
ARG TARGETARCH
RUN scripts/build.sh "$(uname -m)-unknown-linux-musl" "/$TARGETARCH/doordie"

# Agents leave processes behind, and something has to reap them. With this, `docker run` works
# without --init. Fetched on the build platform, so that no emulator is needed.
FROM --platform=$BUILDPLATFORM alpine:3.25.1 AS init
ARG TARGETARCH
RUN case $TARGETARCH in amd64) arch=x86_64 ;; arm64) arch=aarch64 ;; *) exit 1 ;; esac && \
    apk fetch -q --no-cache --stdout --arch $arch --keys-dir /usr/share/apk/keys/$arch \
        tini-static | tar -xzO sbin/tini-static > /tini && \
    test -s /tini
# The folder belongs to the user outside, which git would refuse to work with.
RUN printf '[safe]\n\tdirectory = /work\n' > /gitconfig

FROM alpine:3.25.1
ARG TARGETARCH
COPY --from=init --chmod=755 /tini /sbin/tini
COPY --from=build --chmod=755 /$TARGETARCH/doordie /usr/local/bin/doordie
COPY --from=init /gitconfig /etc/gitconfig
ENV DOORDIE_CONTAINER=1
WORKDIR /work
# -s keeps it quiet and useful when someone passes --init as well.
ENTRYPOINT ["/sbin/tini", "-s", "--", "doordie"]
