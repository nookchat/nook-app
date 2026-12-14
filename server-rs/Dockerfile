# The Nook server in Rust: one small program on an empty Alpine. It is built on the machine's own
# platform for the one it is for, so the arm64 image does not wait on an emulated compiler.
FROM --platform=$BUILDPLATFORM tonistiigi/xx:1.6.1 AS xx

FROM --platform=$BUILDPLATFORM rust:1-alpine AS build
COPY --from=xx / /
RUN apk add --no-cache clang lld
ARG TARGETPLATFORM
RUN xx-apk add --no-cache musl-dev gcc
WORKDIR /src
COPY . .
RUN xx-cargo build --release --locked --target-dir /out \
 && cp "/out/$(xx-cargo --print-target-triple)/release/nook-server" /nook-server \
 && xx-verify --static /nook-server

FROM alpine:3.22
LABEL org.opencontainers.image.title="nook" \
      org.opencontainers.image.description="Nook server: end to end encrypted spaces in Postgres, one WebSocket per device, clustered across several operators"

# The same user, number and folder as the Node image has, so either can use the other's volume.
ENV NOOK_DATA=/data
RUN addgroup -g 1000 node && adduser -u 1000 -G node -D node && mkdir -p /data && chown node:node /data
COPY --from=build /nook-server /usr/local/bin/nook-server
EXPOSE 8787

USER node

HEALTHCHECK --interval=30s --timeout=3s --retries=3 \
  CMD wget -qO- http://localhost:8787/api/v1/health || exit 1

CMD ["nook-server"]
