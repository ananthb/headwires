#
# headwire-agent — management transport and ubus relay (design §6.1, §6.2)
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
  # or be pulled in by it (invariant 2). The confirm is a ubus call the HEAD
  # makes through this relay; the agent holds no confirmation logic.
  #
  DEPENDS:=+umdns
endef

define Package/headwire-agent/description
  Noise_XX_25519_ChaChaPoly_BLAKE2s over TCP on the management VLAN. The
  device generates its identity at first boot and dials out to every HEAD it
  holds — seeded or DNS-SD-discovered — so there is no inbound listener on
  the WIRE. Each session is relayed to ubusd as one client connection: no
  RPC of its own, byte relay only (section 6.2).
endef

define Build/Prepare
	mkdir -p $(PKG_BUILD_DIR)
endef

define Build/Compile
	test -x "$(HW_RUST_BIN_DIR)/headwire-agent" || { \
		echo "ERROR: missing prebuilt binary $(HW_RUST_BIN_DIR)/headwire-agent (set HW_RUST_BIN_DIR or build via feed/sdk-build.sh)" >&2; \
		exit 1; \
	}
endef

define Package/headwire-agent/install
	$(INSTALL_DIR) $(1)/sbin
	$(INSTALL_BIN) $(HW_RUST_BIN_DIR)/headwire-agent $(1)/sbin/

	$(INSTALL_DIR) $(1)/etc/init.d
	$(INSTALL_BIN) ./files/headwire-agent.init $(1)/etc/init.d/headwire-agent
endef

$(eval $(call BuildPackage,headwire-agent))
