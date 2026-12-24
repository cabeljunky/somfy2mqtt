# FINOS CALM CLI with Chromium, for `calm validate` and `calm docify --export-diagrams`. calm-cli.sh builds it; it is not published.
ARG NODE_IMAGE=public.ecr.aws/docker/library/node:22-alpine@sha256:83d923b3c7447fd998cbada9d918d67f64efc7375a104f4ce681f0e8cd496400
FROM ${NODE_IMAGE}

ARG CALM_CLI_VERSION=1.76.0
RUN apk add --no-cache chromium font-noto \
  && npm install --global --no-fund --no-audit --no-update-notifier "@finos/calm-cli@${CALM_CLI_VERSION}" \
  && npm cache clean --force

ENV HOME=/tmp npm_config_update_notifier=false CALM_BROWSER=/usr/bin/chromium-browser
USER node
ENTRYPOINT ["calm"]
