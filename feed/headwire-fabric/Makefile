#
# headwire-fabric — announcements, port roles, link auth, root election (design §2.2–§2.4, §5)
#

include $(TOPDIR)/rules.mk

PKG_NAME:=headwire-fabric
PKG_RELEASE:=2

PKG_LICENSE:=GPL-2.0-only
PKG_MAINTAINER:=Headwires

PKG_BUILD_DIR:=$(BUILD_DIR)/$(PKG_NAME)

include $(INCLUDE_DIR)/package.mk

define Package/headwire-fabric
  SECTION:=net
  CATEGORY:=Network
  TITLE:=Headwires fabric daemon
  #
  # ustp because the kernel bridge speaks 802.1D-1998, whose convergence
  # timers are far too slow (§5.1). ip-bridge supplies the `bridge` CLI for
  # VLAN filtering, port isolation (§5.10), and neigh_suppress (§5.1).
  # Everything else is local and runs with the HEAD unreachable (invariant 1).
  #
  DEPENDS:=+ustp +ip-bridge
endef

define Package/headwire-fabric/description
  Pure-Rust static daemon implementing fabric announcements over ethertype
  0x8899, port role detection with quarantine-before-bridging, Noise_XX link
  authentication, wires.signed gossip, multi-WIRE root election with
  promote/demote scripts, and graceful degradation below 64 MB RAM (§2.2–§2.4,
  §5.1–§5.3, §5.9–§5.12).
endef

define Build/Prepare
	mkdir -p $(PKG_BUILD_DIR)
endef

define Build/Configure
endef

define Build/Compile
	test -x "$(HW_RUST_BIN_DIR)/headwire-fabric" || { \
		echo "ERROR: missing prebuilt binary $(HW_RUST_BIN_DIR)/headwire-fabric (set HW_RUST_BIN_DIR or build via feed/sdk-build.sh)" >&2; \
		exit 1; \
	}
endef

define Package/headwire-fabric/install
	$(INSTALL_DIR) $(1)/sbin
	$(INSTALL_BIN) $(HW_RUST_BIN_DIR)/headwire-fabric $(1)/sbin/
	$(INSTALL_BIN) ./files/headwire-promote $(1)/sbin/headwire-promote
	$(INSTALL_BIN) ./files/headwire-demote $(1)/sbin/headwire-demote
	$(INSTALL_BIN) ./files/headwire-degrade $(1)/sbin/headwire-degrade

	$(INSTALL_DIR) $(1)/etc/init.d
	$(INSTALL_BIN) ./files/headwire-fabric.init $(1)/etc/init.d/headwire-fabric
endef

$(eval $(call BuildPackage,headwire-fabric))
