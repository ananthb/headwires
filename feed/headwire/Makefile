#
# headwire — unified on-device daemon (design §3, §4, §6.1, §6.2, §6.4, §8)
#

include $(TOPDIR)/rules.mk

PKG_NAME:=headwire
PKG_RELEASE:=2

PKG_LICENSE:=GPL-2.0-only
PKG_MAINTAINER:=Headwires

PKG_BUILD_DIR:=$(BUILD_DIR)/$(PKG_NAME)

include $(INCLUDE_DIR)/package.mk

define Package/headwire
  SECTION:=net
  CATEGORY:=Network
  TITLE:=Headwires unified on-device daemon
  DEPENDS:=+umdns +iwinfo
endef

define Package/headwire/description
  Single stripped static Rust binary combining the commit-confirm watchdog and
  boot counter (headwire.safety), sysupgrade verification and trigger
  (headwire.upgrade), and the Noise_XX_25519_ChaChaPoly_BLAKE2s management
  transport and ubus relay.

  Starts early (START=09) under procd respawn; on any crash inside a confirm
  window, procd respawns headwire which immediately sees /var/run/headwire.pending
  and rolls back to lastgood before starting the transport.
endef

define Build/Prepare
	mkdir -p $(PKG_BUILD_DIR)
endef

define Build/Compile
	test -x "$(HW_RUST_BIN_DIR)/headwire" || { \
		echo "ERROR: missing prebuilt binary $(HW_RUST_BIN_DIR)/headwire (set HW_RUST_BIN_DIR or build via feed/sdk-build.sh)" >&2; \
		exit 1; \
	}
endef

define Package/headwire/conffiles
/etc/headwire/bootcount
endef

define Package/headwire/install
	$(INSTALL_DIR) $(1)/sbin
	$(INSTALL_BIN) $(HW_RUST_BIN_DIR)/headwire $(1)/sbin/
	$(INSTALL_BIN) ./files/headwire-apply $(1)/sbin/headwire-apply

	$(INSTALL_DIR) $(1)/etc/init.d
	$(INSTALL_BIN) ./files/headwire.init $(1)/etc/init.d/headwire

	$(INSTALL_DIR) $(1)/etc/headwire/config/gen
	$(INSTALL_DIR) $(1)/etc/headwire/bootstrap/config
endef

$(eval $(call BuildPackage,headwire))
