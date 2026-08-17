#
# headwire-agent — Noise transport and ubus proxy (design §6.1, §6.2)
#
# SKELETON. Declares metadata and dependencies so the feed indexes and an image
# profile resolves; builds and installs nothing. Phase 2.
#

include $(TOPDIR)/rules.mk

PKG_NAME:=headwire-agent
PKG_RELEASE:=1

PKG_LICENSE:=GPL-2.0-only
PKG_MAINTAINER:=Headwires

PKG_BUILD_DIR:=$(BUILD_DIR)/$(PKG_NAME)

include $(INCLUDE_DIR)/package.mk

define Package/headwire-agent
  SECTION:=net
  CATEGORY:=Network
  TITLE:=Headwires management transport
  #
  # Note what is absent: headwire-safety. The watchdog must roll back a config
  # that severed this transport, so it cannot depend on it, share its process,
  # or be pulled in by it (invariant 2). The dependency runs the other way and
  # only as far as a ubus call.
  #
  DEPENDS:=+libubox +libubus
endef

define Package/headwire-agent/description
  Noise_XX_25519_ChaChaPoly_BLAKE2s over TCP on the management VLAN, with ubus
  multiplexed over the session. The device dials out, so there is no inbound
  listener on the WIRE.

  Not yet implemented. Phase 2, after the watchdog and before fabric work.
endef

define Build/Prepare
	mkdir -p $(PKG_BUILD_DIR)
endef

define Build/Configure
endef

define Build/Compile
endef

define Package/headwire-agent/install
	$(INSTALL_DIR) $(1)/sbin
endef

$(eval $(call BuildPackage,headwire-agent))
