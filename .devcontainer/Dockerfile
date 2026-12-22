FROM mcr.microsoft.com/devcontainers/rust:1-bookworm

ARG TZ
ENV TZ="$TZ"

RUN apt-get update && apt-get install -y --no-install-recommends \
  fzf \
  vim \
  iptables \
  ipset \
  dnsutils \
  aggregate \
  pkg-config \
  # Window system headers for eframe/winit (cargo build, cargo test)
  libwayland-dev \
  libxkbcommon-dev \
  libxcb-render0-dev \
  libxcb-shape0-dev \
  libxcb-xfixes0-dev \
  libgl1-mesa-dev \
  # Linux installers (cargo xtask bundle --target deb,rpm,appimage)
  rpm \
  cpio \
  file \
  libfuse2 \
  libgtk-3-dev \
  librsvg2-dev \
  && apt-get clean && rm -rf /var/lib/apt/lists/*

# Install git-delta
ARG GIT_DELTA_VERSION=0.18.2
RUN ARCH=$(dpkg --print-architecture) && \
  wget -q "https://github.com/dandavison/delta/releases/download/${GIT_DELTA_VERSION}/git-delta_${GIT_DELTA_VERSION}_${ARCH}.deb" && \
  dpkg -i "git-delta_${GIT_DELTA_VERSION}_${ARCH}.deb" && \
  rm "git-delta_${GIT_DELTA_VERSION}_${ARCH}.deb"

# Create directories with proper permissions
RUN mkdir -p /workspace /home/vscode/.claude && \
  chown -R vscode:vscode /workspace /home/vscode/.claude

WORKDIR /workspace
