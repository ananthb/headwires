#
# headwire-safety — commit-confirm watchdog and boot counter (design §6.4)
#

include $(TOPDIR)/rules.mk

PKG_NAME:=headwire-safety
PKG_RELEASE:=1

PKG_LICENSE:=GPL-2.0-only
PKG_MAINTAINER:=Headwires

PKG_BUILD_DIR:=$(BUILD_DIR)/$(PKG_NAME)

include $(INCLUDE_DIR)/package.mk

define Package/headwire-safety
  SECTION:=net
  CATEGORY:=Network
  TITLE:=Headwires commit-confirm watchdog
endef

define Package/headwire-safety/description
  Applies HEAD-rendered configuration with a 90 s commit-confirm window and
  maintains the persistent boot counter that escapes reboot loops.

  Deliberately depends on neither headwire-agent nor the management transport:
  a config that severs the tunnel must still roll back, so the only input this
  daemon takes is a one-way confirm over ubus and the only thing it does with
  the absence of one is revert. See design section 6.4.
endef

define Build/Prepare
	mkdir -p $(PKG_BUILD_DIR)
endef

define Build/Compile
	test -x "$(HW_RUST_BIN_DIR)/headwire-safety" || { \
		echo "ERROR: missing prebuilt binary $(HW_RUST_BIN_DIR)/headwire-safety (set HW_RUST_BIN_DIR or build via feed/sdk-build.sh)" >&2; \
		exit 1; \
	}
endef

define Package/headwire-safety/conffiles
/etc/headwire/bootcount
endef

define Package/headwire-safety/install
	$(INSTALL_DIR) $(1)/sbin
	$(INSTALL_BIN) $(HW_RUST_BIN_DIR)/headwire-safety $(1)/sbin/
	$(INSTALL_BIN) ./files/headwire-apply $(1)/sbin/headwire-apply

	$(INSTALL_DIR) $(1)/etc/init.d
	$(INSTALL_BIN) ./files/headwire-safety.init $(1)/etc/init.d/headwire-safety

	$(INSTALL_DIR) $(1)/etc/headwire/config/gen
	$(INSTALL_DIR) $(1)/etc/headwire/bootstrap/config
endef

$(eval $(call BuildPackage,headwire-safety))
