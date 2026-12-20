# Test-only toolchain with Python and OpenSSL for the isolated HTTPS gateway.
FROM docker.io/library/rust@sha256:93ce27a88655056a51dbdd8f5f2d7ddc071c7b0070fb288a37b5a285fc83971e
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
RUN cargo fetch --locked
COPY src/ src/
COPY schemas/ schemas/
RUN CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0 cargo build --locked --offline -j 4 \
    && cp target/debug/suyori /usr/local/bin/
COPY tests/container/edge.py tests/container/link.py /fixture/
CMD ["python3", "/fixture/edge.py"]
