# syntax=docker/dockerfile:1

# The release workflow replaces this stage with the binaries it has already built.
FROM rust:1.100.1-alpine3.25 AS build
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY . .
ARG TARGETARCH
RUN scripts/build.sh "$(uname -m)-unknown-linux-musl" "/$TARGETARCH/doordie"

FROM alpine:3.25.1
ARG TARGETARCH
COPY --from=build --chmod=755 /$TARGETARCH/doordie /usr/local/bin/doordie
WORKDIR /work
ENTRYPOINT ["doordie"]
