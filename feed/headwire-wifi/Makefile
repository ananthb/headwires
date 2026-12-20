#
# headwire-wifi — hostapd/wpa_supplicant glue, backhaul vifs (design §5.4, §5.8, §5.10, §5.11)
#

include $(TOPDIR)/rules.mk

PKG_NAME:=headwire-wifi
PKG_RELEASE:=1

PKG_LICENSE:=GPL-2.0-only
PKG_MAINTAINER:=Headwires

PKG_BUILD_DIR:=$(BUILD_DIR)/$(PKG_NAME)

include $(INCLUDE_DIR)/package.mk

define Package/headwire-wifi
  SECTION:=net
  CATEGORY:=Network
  TITLE:=Headwires backhaul radio management
  #
  # wpad-openssl specifically, not wpad. DPP is built only into the `full`
  # variant; wpad-wolfssl omits it entirely and wpad-mbedtls has it compiled in
  # but unproven at runtime (§12). The backhaul has no other key management —
  # there is no password to fall back to. `iw` supplies scan dump queries.
  #
  DEPENDS:=+wpad-openssl +iw
endef

define Package/headwire-wifi/description
  Pure-Rust static daemon managing the hidden 4-address DPP backhaul AP
  (`bh-ap`) and hot-standby STA (`bh-sta`), deterministic loop-free parent
  selection from beacon vendor IEs, deny_mac_file revocation enforcement,
  meshing toggle teardown, and OTA DPP relay hooks (§5.4, §5.7, §5.8, §5.10,
  §5.11).

  Hardware seams tracked under doc/design.md §12 remain marked in source:
  DPP + 4-addr + hidden BSS, `wds_sta=1` without `bridge=`/`wds_bridge=`,
  beacon IE size headroom, hot-standby stability, and wpad-mbedtls EC coverage.
endef

define Build/Prepare
	mkdir -p $(PKG_BUILD_DIR)
endef

define Build/Configure
endef

define Build/Compile
	test -x "$(HW_RUST_BIN_DIR)/headwire-wifi" || { \
		echo "ERROR: missing prebuilt binary $(HW_RUST_BIN_DIR)/headwire-wifi (set HW_RUST_BIN_DIR or build via feed/sdk-build.sh)" >&2; \
		exit 1; \
	}
endef

define Package/headwire-wifi/install
	$(INSTALL_DIR) $(1)/sbin
	$(INSTALL_BIN) $(HW_RUST_BIN_DIR)/headwire-wifi $(1)/sbin/

	$(INSTALL_DIR) $(1)/etc/init.d
	$(INSTALL_BIN) ./files/headwire-wifi.init $(1)/etc/init.d/headwire-wifi
endef

$(eval $(call BuildPackage,headwire-wifi))
