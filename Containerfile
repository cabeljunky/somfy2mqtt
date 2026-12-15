ARG CONTAINER_REGISTRY=docker.io/library

FROM ${CONTAINER_REGISTRY}/python:3.13-slim-bookworm AS build

ENV VIRTUAL_ENV=/opt/venv
ENV PATH="/opt/venv/bin:${PATH}"
ENV LD_LIBRARY_PATH="/usr/local/lib"

WORKDIR /opt/somfy

RUN apt-get update && apt-get install -y --no-install-recommends \
    build-essential \
    git \
    swig \
    ca-certificates \
    libffi-dev \
    zlib1g-dev \
    && rm -rf /var/lib/apt/lists/* \
    && python -m venv "${VIRTUAL_ENV}"

COPY requirements.txt ./
RUN pip install --no-cache-dir -r requirements.txt

RUN git clone --depth 1 https://github.com/joan2937/pigpio.git /tmp/pigpio \
    && make -C /tmp/pigpio \
    && make -C /tmp/pigpio install \
    && git clone --depth 1 https://github.com/joan2937/lg.git /tmp/lg \
    && make -C /tmp/lg \
    && make -C /tmp/lg install \
    && pip install --no-cache-dir --no-deps --force-reinstall /tmp/lg/PY_LGPIO \
    && ldconfig \
    && rm -rf /tmp/pigpio /tmp/lg

FROM scratch AS runtime

ENV VIRTUAL_ENV=/opt/venv
ENV PATH="/opt/venv/bin:/usr/local/bin:/usr/local/sbin"
ENV LD_LIBRARY_PATH="/usr/local/lib"

COPY --from=build /opt/venv /opt/venv
COPY --from=build /usr/local /usr/local
COPY --from=build /lib /lib
COPY --from=build /usr/lib /usr/lib
COPY --from=build /etc/ssl/certs /etc/ssl/certs
COPY --from=build /usr/share/zoneinfo /usr/share/zoneinfo
COPY --from=build /etc/passwd /etc/passwd
COPY --from=build /etc/group /etc/group

COPY ./*.py /opt/somfy/
COPY ./html /opt/somfy/html/
COPY ./defaultConfig.conf /opt/somfy/defaultConfig.conf
COPY ./defaultConfig.conf /opt/somfy/config/operateShutters.conf

VOLUME ["/opt/somfy/config", "/opt/somfy/log"]
EXPOSE 80 443

# Local GPIO access and the configured web ports require root in this app.
USER 0:0
ENTRYPOINT ["python", "/opt/somfy/entrypoint.py"]
