#
# headwire-base — meta-package and image invariants (design §3)
#

include $(TOPDIR)/rules.mk

PKG_NAME:=headwire-base
PKG_RELEASE:=1

PKG_LICENSE:=GPL-2.0-only
PKG_MAINTAINER:=Headwires

include $(INCLUDE_DIR)/package.mk

define Package/headwire-base
  SECTION:=net
  CATEGORY:=Network
  TITLE:=Headwires base system
  #
  # One image per profile, role decided at runtime (§3). Every WIRE carries the
  # gateway software whether or not it is currently a gateway, so dnsmasq and
  # odhcpd are unconditional here rather than pulled in by a gateway variant.
  # There is no AP image and no gateway image; promoting a WIRE is a config
  # flip, which is what makes WIREs interchangeable.
  #
  # wpad-openssl, not a basic variant: DPP is compiled in only for the `full`
  # variant (§12), and the backhaul security model is entirely DPP.
  #
  #
  # umdns is the device side of section 6.5: the agent discovers on-site
  # HEADs by querying it over ubus. WIREs advertise nothing — resolution
  # only.
  #
  DEPENDS:= \
	+headwire-safety \
	+headwire-agent \
	+headwire-fabric \
	+headwire-wifi \
	+wpad-openssl \
	+mstpd \
	+lldpd \
	+usteer \
	+dnsmasq \
	+odhcpd \
	+firewall4 \
	+umdns
endef

define Package/headwire-base/description
  Pulls in the Headwires package set and installs the pieces that are the same
  on every WIRE regardless of profile or role.

  Deliberately absent: luci, uhttpd, and the rpcd HTTP transport. There is no
  on-device UI, and the management transport dials out (section 6.1), so a WIRE
  has no inbound listener at all.
endef

# Nothing to compile: a dependency set plus two files.
define Build/Compile
endef

define Package/headwire-base/install
	$(INSTALL_DIR) $(1)/etc/uci-defaults
	$(INSTALL_BIN) ./files/99-headwire $(1)/etc/uci-defaults/99-headwire

	# Package-provided upgrade preservation. Section 3 says sysupgrade.conf,
	# which is the user-owned file; a package writing into it would clobber
	# operator edits on every upgrade. keep.d is the package-facing half of
	# the same mechanism and is what is used here.
	$(INSTALL_DIR) $(1)/lib/upgrade/keep.d
	$(INSTALL_DATA) ./files/keep.d-headwire $(1)/lib/upgrade/keep.d/headwire
endef

$(eval $(call BuildPackage,headwire-base))
