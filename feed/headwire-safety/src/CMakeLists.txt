cmake_minimum_required(VERSION 3.13)

project(headwire-safety C)

add_definitions(-Os -Wall -Wextra -Werror --std=gnu99 -ffunction-sections -fdata-sections)

# Section GC, because binary size is a live constraint (design §2). The target
# is always GNU ld; the Apple branch exists only so the host compile-check in
# `nix develop .#device` can link, and never runs on a WIRE.
if(APPLE)
  set(CMAKE_EXE_LINKER_FLAGS "${CMAKE_EXE_LINKER_FLAGS} -Wl,-dead_strip")
else()
  set(CMAKE_EXE_LINKER_FLAGS "${CMAKE_EXE_LINKER_FLAGS} -Wl,--gc-sections")
endif()

find_library(ubox NAMES ubox)
find_library(ubus NAMES ubus)

add_executable(headwire-safety
	main.c
	store.c
	bootcount.c
	ubus.c
	util.c
)

target_link_libraries(headwire-safety ${ubox} ${ubus})

install(TARGETS headwire-safety RUNTIME DESTINATION sbin)
