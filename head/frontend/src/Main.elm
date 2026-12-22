module Main exposing (main)

import Browser
import Dict exposing (Dict)
import Html
    exposing
        ( Html
        , a
        , button
        , code
        , details
        , div
        , form
        , h1
        , h2
        , h3
        , header
        , input
        , label
        , main_
        , nav
        , option
        , p
        , section
        , select
        , span
        , strong
        , summary
        , table
        , tbody
        , td
        , text
        , th
        , thead
        , tr
        )
import Html.Attributes
    exposing
        ( attribute
        , class
        , classList
        , colspan
        , disabled
        , for
        , href
        , id
        , maxlength
        , minlength
        , placeholder
        , rel
        , required
        , selected
        , style
        , target
        , title
        , type_
        , value
        )
import Html.Events exposing (onClick, onInput, onSubmit)
import Http
import Json.Decode as Decode exposing (Decoder)
import Json.Encode as Encode
import Set
import Time
import Url



-- MAIN


main : Program () Model Msg
main =
    Browser.element
        { init = init
        , update = update
        , subscriptions = subscriptions
        , view = view
        }



-- CONSTANTS


upgradePollIntervalMs : Float
upgradePollIntervalMs =
    3000



-- TYPES


type Tab
    = OverviewTab
    | WifiTab
    | FabricTab
    | RfTab
    | UpgradesTab
    | HealthTab
    | ClusterTab


type FeedbackKind
    = FeedbackOk
    | FeedbackErr
    | FeedbackInfo


type alias Feedback =
    { kind : FeedbackKind
    , message : String
    }


type ApiError
    = HttpError Int String
    | NetworkError String
    | TimeoutError
    | DecodeError String
    | BadUrlError String


type LoadState a
    = NotAsked
    | Loading
    | Loaded a
    | Failed String



-- STATUS TYPES


type alias WifiStaStatus =
    { name : String
    , device : String
    , ssid : String
    , bssid : Maybe String
    , security : String
    , untrusted : Bool
    , captivePortal : Bool
    , metric : Maybe Int
    }


type alias CellularStatus =
    { name : String
    , device : String
    , apn : Maybe String
    , mtu : Maybe Int
    , metric : Maybe Int
    }


type alias TailscaleConfigSummary =
    { enabled : Bool
    , advertiseExitNode : Bool
    , acceptRoutes : Bool
    , ssh : Bool
    , hasAuthKey : Bool
    , advertiseRoutes : List String
    , tailnetDomain : Maybe String
    }


type alias WireStatus =
    { wireId : String
    , name : String
    , connected : Bool
    , board : Maybe String
    , wanPort : Maybe String
    , wifiSta : List WifiStaStatus
    , cellular : Maybe CellularStatus
    }


type alias SiteStatus =
    { siteId : String
    , name : String
    , lanCidr : Maybe String
    , apSsid : Maybe String
    , tailscaleConfig : Maybe TailscaleConfigSummary
    , wires : List WireStatus
    }


type alias StatusSnapshot =
    { siteId : String
    , generation : Maybe Int
    , connectedWires : List String
    , sites : List SiteStatus
    }


type alias IntentGeneration =
    { generation : Int
    , createdAt : String
    , author : String
    , note : String
    }


type alias WifiNetwork =
    { ssid : String
    , bssid : Maybe String
    , band : String
    , channel : Int
    , security : String
    , signalDbm : Int
    }


type alias TailscaleLive =
    { backendState : String
    , hostname : Maybe String
    , tailscaleIps : List String
    , authUrl : Maybe String
    }



-- FABRIC & BACKHAUL TYPES


type alias PendingWire =
    { wireId : String
    , fingerprint : String
    , pubkey : String
    , firstSeen : String
    , lastSeen : String
    , reportedBy : String
    , observedPort : String
    }


type alias ApprovedWire =
    { wireId : String
    , pubkey : String
    , approvedAt : String
    , approvedBy : String
    }


type alias WireFabricLive =
    { isRoot : Maybe Bool
    , uplinkState : Maybe String
    , pathCost : Maybe Int
    , hopCount : Maybe Int
    , parentId : Maybe String
    , downstreamCount : Maybe Int
    }


type alias FabricAlert =
    { at : String
    , wireId : String
    , message : String
    }


type alias FabricStatus =
    { wiresVersion : Maybe Int
    , pending : List PendingWire
    , approved : List ApprovedWire
    , wires : Dict String WireFabricLive
    , alerts : List FabricAlert
    }


type alias WireBackhaulLive =
    { parentWireId : Maybe String
    , phyRateMbps : Maybe Int
    , channel : Maybe Int
    , freqMhz : Maybe Int
    , mode : Maybe String
    , peersCount : Maybe Int
    }


type alias DppRelayFrame =
    { enrolleeMac : String
    , freqMhz : Int
    , frameType : Int
    , bootstrapMethod : String
    }


type alias DppRelayEvent =
    { at : String
    , wireId : String
    , frame : DppRelayFrame
    }


type alias BackhaulStatus =
    { dppCsign : String
    , meshing : Bool
    , wires : Dict String WireBackhaulLive
    , dppRelayEvents : List DppRelayEvent
    }



-- RF & ROAMING TYPES


type alias RadioAssignment =
    { channel : Int
    , htmode : String
    , txpowerDbm : Int
    }


type alias RfPlan =
    { version : Int
    , computedAt : String
    , backhaulChannel : Maybe Int
    , backhaulBand : Maybe String
    , assignments : Dict String (Dict String RadioAssignment)
    }


type alias WireTelemetry =
    { wireId : String
    , radioCount : Int
    }


type alias BssRoamingSummary =
    { macaddr : String
    , mobilityDomain : String
    , nasid : String
    , wpaKeyMgmt : String
    , r0khCount : Int
    , r1khCount : Int
    , rrmNeighborsCount : Int
    }


type alias WireRoamingSummary =
    { usteerEnabled : Bool
    , usteerSsids : List String
    , usteerPeerAddrs : List String
    , bss : Dict String (Dict String BssRoamingSummary)
    }


type alias RfStatus =
    { plan : Maybe RfPlan
    , telemetry : List WireTelemetry
    , roamingSummary : Dict String WireRoamingSummary
    }



-- UPGRADE TYPES


type alias UpgradeWireStatus =
    { runId : String
    , wireId : String
    , wave : Int
    , state : String
    , startedAt : Maybe String
    , finishedAt : Maybe String
    , fromVersion : Maybe String
    , toVersion : Maybe String
    , error : Maybe String
    }


type alias UpgradeRun =
    { runId : String
    , targetRelease : String
    , state : String
    , currentWave : Int
    , totalWaves : Int
    , startedAt : String
    , finishedAt : Maybe String
    , error : Maybe String
    , wires : List UpgradeWireStatus
    }



-- TELEMETRY & ALERT TYPES


type alias WireTelemetrySnapshot =
    { wireId : String
    , collectedAt : String
    , connected : Bool
    , memTotalKb : Maybe Int
    , memAvailableKb : Maybe Int
    , oomKillCount : Int
    , degraded : Maybe Bool
    , uplinkState : Maybe String
    , pathCost : Maybe Int
    , parentId : Maybe String
    , hopCount : Maybe Int
    , downstreamCount : Int
    , backhaulPhyRateMbps : Maybe Int
    , reparentCount10m : Int
    , rstpTcCount : Int
    , configGeneration : Maybe Int
    , expectedGeneration : Maybe Int
    , configDrifted : Bool
    , driftedFiles : List String
    , rollbackCount : Int
    , lastRollbackReason : Maybe String
    , firmwareVersion : Maybe String
    }


type alias AlertItem =
    { id : Int
    , at : String
    , wireId : String
    , severity : String
    , kind : String
    , message : String
    , acked : Bool
    }


type alias TelemetryPayload =
    { snapshots : List WireTelemetrySnapshot
    , alerts : List AlertItem
    }



-- CLUSTER TYPES


type alias HeadNodeMeta =
    { raftAddr : String
    , httpAddr : String
    , mgmtEndpoint : String
    , pubkeyHex : String
    , headId : Maybe String
    }


type alias AutoHaStatus =
    { approvedWires : Int
    , targetVoters : Int
    , caughtUpLearners : List Int
    , maxVoters : Int
    }


type alias ClusterStatus =
    { enabled : Bool
    , clustered : Bool
    , isLeader : Bool
    , role : String
    , nodeId : Maybe Int
    , leaderId : Maybe Int
    , leaderHttpAddr : Maybe String
    , currentTerm : Int
    , lastApplied : Maybe Int
    , voters : List Int
    , learners : List Int
    , nodes : Dict String HeadNodeMeta
    , autoHa : AutoHaStatus
    }



-- NETWORKS & PORTS TYPES


type alias NetworkAssignedPort =
    { wireId : String
    , wireName : String
    , portName : String
    }


type alias NetworkSummary =
    { name : String
    , vlan : Int
    , vlanName : Maybe String
    , kind : String
    , internet : Bool
    , mdnsReflect : Bool
    , allowFromMain : Bool
    , ipv4Subnet : Maybe String
    , security : String
    , hasPassphrase : Bool
    , radiusServer : Maybe String
    , radiusPort : Maybe Int
    , hasRadiusSecret : Bool
    , txpower : String
    , txpowerDbm : Maybe Int
    , bands : List String
    , isolate : Bool
    , assignedPorts : List NetworkAssignedPort
    }


type alias NetworkWireSummary =
    { wireId : String
    , name : String
    , board : Maybe String
    , connected : Bool
    , wanPort : Maybe String
    , availablePorts : List String
    , portAssignments : Dict String String
    }


type alias NetworksSnapshot =
    { generation : Maybe Int
    , networks : List NetworkSummary
    , wires : List NetworkWireSummary
    }



-- FORM TYPES


type alias SetupForm =
    { routerName : String
    , siteName : String
    , country : String
    , lanCidr : String
    , wanPort : String
    , apSsid : String
    , apPassphrase : String
    , apSecurity : String
    , cellularDevice : String
    , cellularApn : String
    , tsEnabled : Bool
    , tsAuthKey : String
    , tsDomain : String
    , tsExitNode : Bool
    , tsAcceptRoutes : Bool
    , tsSsh : Bool
    }


type alias JoinForm =
    { ssid : String
    , band : String
    , security : String
    , passphrase : String
    , bssid : String
    , untrusted : Bool
    , captivePortal : Bool
    , selectedKey : String
    }


type alias TailscaleForm =
    { enabled : Bool
    , authKey : String
    , domain : String
    , exitNode : Bool
    , acceptRoutes : Bool
    , ssh : Bool
    , clearKey : Bool
    }


type alias CellularForm =
    { enabled : Bool
    , device : String
    , apn : String
    , mtu : String
    , metric : String
    }


type alias ArmPortForm =
    { wireId : String
    , portName : String
    , durationS : String
    }


type alias UpgradeForm =
    { targetRelease : String
    , asuUrl : String
    , packages : String
    }


type alias AddMemberForm =
    { nodeId : String
    , pubkey : String
    , mgmtEndpoint : String
    , raftAddr : String
    , httpAddr : String
    }


type alias RemoveConfirm =
    { nodeId : Int
    , headId : String
    }


type alias NetworkForm =
    { originalName : Maybe String
    , kind : String
    , name : String
    , security : String
    , passphrase : String
    , hasPassphrase : Bool
    , radiusServer : String
    , radiusPort : String
    , radiusSecret : String
    , hasRadiusSecret : Bool
    , txpower : String
    , txpowerDbm : String
    , vlan : String
    , bands : List String
    , isolate : Bool
    , internet : Bool
    , mdnsReflect : Bool
    , allowFromMain : Bool
    }



-- MODEL


type alias Model =
    { status : LoadState StatusSnapshot
    , activeTab : Tab
    , expertMode : Bool
    , selectedWire : String
    , formsInitialized : Bool
    , inFlight : Int
    , feedback : Maybe Feedback
    , setupForm : SetupForm
    , joinForm : JoinForm
    , scannedNetworks : Maybe (List WifiNetwork)
    , tsForm : TailscaleForm
    , tsLive : LoadState TailscaleLive
    , cellForm : CellularForm
    , intentHistory : LoadState (List IntentGeneration)
    , confirmRollbackGen : Maybe Int
    , fabric : LoadState FabricStatus
    , backhaul : LoadState BackhaulStatus
    , confirmRevokeWire : Maybe String
    , armPortForm : Maybe ArmPortForm
    , rf : LoadState RfStatus
    , upgrades : LoadState (List UpgradeRun)
    , upgradeForm : UpgradeForm
    , alerts : LoadState (List AlertItem)
    , showAckedAlerts : Bool
    , telemetry : LoadState TelemetryPayload
    , cluster : LoadState ClusterStatus
    , confirmRemoveMember : Maybe RemoveConfirm
    , addMemberForm : AddMemberForm
    , promoteVoterIds : String
    , activeAlertCount : Int
    , networks : LoadState NetworksSnapshot
    , networkForm : Maybe NetworkForm
    , confirmDeleteNetwork : Maybe String
    , manualPortInputs : Dict String String
    , manualPortNetworks : Dict String String
    }


initialSetupForm : SetupForm
initialSetupForm =
    { routerName = ""
    , siteName = ""
    , country = "US"
    , lanCidr = ""
    , wanPort = ""
    , apSsid = ""
    , apPassphrase = ""
    , apSecurity = "sae-mixed"
    , cellularDevice = ""
    , cellularApn = ""
    , tsEnabled = False
    , tsAuthKey = ""
    , tsDomain = ""
    , tsExitNode = False
    , tsAcceptRoutes = True
    , tsSsh = False
    }


initialJoinForm : JoinForm
initialJoinForm =
    { ssid = ""
    , band = "5g"
    , security = "sae-mixed"
    , passphrase = ""
    , bssid = ""
    , untrusted = True
    , captivePortal = False
    , selectedKey = ""
    }


initialTailscaleForm : TailscaleForm
initialTailscaleForm =
    { enabled = False
    , authKey = ""
    , domain = ""
    , exitNode = False
    , acceptRoutes = True
    , ssh = False
    , clearKey = False
    }


initialCellularForm : CellularForm
initialCellularForm =
    { enabled = False
    , device = ""
    , apn = ""
    , mtu = ""
    , metric = ""
    }


initialUpgradeForm : UpgradeForm
initialUpgradeForm =
    { targetRelease = ""
    , asuUrl = ""
    , packages = ""
    }


initialAddMemberForm : AddMemberForm
initialAddMemberForm =
    { nodeId = ""
    , pubkey = ""
    , mgmtEndpoint = ""
    , raftAddr = ""
    , httpAddr = ""
    }


networkFormForKind : String -> NetworkForm
networkFormForKind rawKind =
    let
        kind =
            normalizeNetworkKind rawKind

        policy =
            defaultPolicyForKind kind

        defaultSecurity =
            if kind == "iot" then
                "psk2"

            else
                "sae-mixed"
    in
    { originalName = Nothing
    , kind = kind
    , name = ""
    , security = defaultSecurity
    , passphrase = ""
    , hasPassphrase = False
    , radiusServer = ""
    , radiusPort = "1812"
    , radiusSecret = ""
    , hasRadiusSecret = False
    , txpower = "auto"
    , txpowerDbm = ""
    , vlan = ""
    , bands = []
    , isolate = policy.isolate
    , internet = policy.internet
    , mdnsReflect = policy.mdnsReflect
    , allowFromMain = policy.allowFromMain
    }


init : () -> ( Model, Cmd Msg )
init _ =
    ( { status = Loading
      , activeTab = OverviewTab
      , expertMode = False
      , selectedWire = ""
      , formsInitialized = False
      , inFlight = 1
      , feedback = Nothing
      , setupForm = initialSetupForm
      , joinForm = initialJoinForm
      , scannedNetworks = Nothing
      , tsForm = initialTailscaleForm
      , tsLive = NotAsked
      , cellForm = initialCellularForm
      , intentHistory = NotAsked
      , confirmRollbackGen = Nothing
      , fabric = NotAsked
      , backhaul = NotAsked
      , confirmRevokeWire = Nothing
      , armPortForm = Nothing
      , rf = NotAsked
      , upgrades = NotAsked
      , upgradeForm = initialUpgradeForm
      , alerts = NotAsked
      , showAckedAlerts = False
      , telemetry = NotAsked
      , cluster = NotAsked
      , confirmRemoveMember = Nothing
      , addMemberForm = initialAddMemberForm
      , promoteVoterIds = ""
      , activeAlertCount = 0
      , networks = NotAsked
      , networkForm = Nothing
      , confirmDeleteNetwork = Nothing
      , manualPortInputs = Dict.empty
      , manualPortNetworks = Dict.empty
      }
    , fetchStatus SyncAll
    )



-- SYNC MODE


type SyncMode
    = SyncNone
    | SyncAll
    | SyncTailscale
    | SyncCellular



-- MSG


type Msg
    = NoOp
    | DismissFeedback
    | SelectTab Tab
    | ToggleExpertMode
    | OpenAlertsBadge
    | RetryStatus
    | SelectWire String
      -- Data responses
    | GotStatus SyncMode (Result ApiError StatusSnapshot)
    | GotNetworks (Result ApiError NetworksSnapshot)
    | GotIntentHistory (Result ApiError (List IntentGeneration))
    | GotTailscale (Result ApiError TailscaleLive)
    | GotFabric (Result ApiError FabricStatus)
    | GotBackhaul (Result ApiError BackhaulStatus)
    | GotRf (Result ApiError RfStatus)
    | GotUpgrades (Result ApiError (List UpgradeRun))
    | GotUpgradesPoll (Result ApiError (List UpgradeRun))
    | GotAlerts Bool (Result ApiError (List AlertItem))
    | GotTelemetry (Result ApiError TelemetryPayload)
    | GotCluster (Result ApiError ClusterStatus)
      -- Setup
    | UpdateSetupRouterName String
    | UpdateSetupSiteName String
    | UpdateSetupCountry String
    | UpdateSetupLanCidr String
    | UpdateSetupWanPort String
    | UpdateSetupApSsid String
    | UpdateSetupApPassphrase String
    | UpdateSetupApSecurity String
    | UpdateSetupCellDevice String
    | UpdateSetupCellApn String
    | ToggleSetupTsEnabled
    | UpdateSetupTsKey String
    | UpdateSetupTsDomain String
    | ToggleSetupTsExit
    | ToggleSetupTsRoutes
    | ToggleSetupTsSsh
    | SubmitSetup
    | GotSetupResult (Result ApiError Int)
      -- Overview actions
    | RefreshOverview
    | RefreshIntentHistory
    | AskRollback Int
    | CancelRollback
    | ConfirmRollback Int
    | GotRollbackResult Int (Result ApiError Int)
    | ScanWifi
    | GotWifiScan (Result ApiError (List WifiNetwork))
    | PickWifiNetwork WifiNetwork
    | UpdateJoinSsid String
    | UpdateJoinBand String
    | UpdateJoinSecurity String
    | UpdateJoinPassphrase String
    | UpdateJoinBssid String
    | ToggleJoinUntrusted
    | ToggleJoinPortal
    | ClearJoinForm
    | SubmitJoinWifi
    | GotJoinResult String (Result ApiError Int)
    | ToggleCaptivePortal String String Bool
    | GotCaptivePortalResult Bool (Result ApiError Int)
    | RefreshTailscale
    | ToggleTsEnabled
    | UpdateTsAuthKey String
    | UpdateTsDomain String
    | ToggleTsExit
    | ToggleTsRoutes
    | ToggleTsSsh
    | ToggleTsClearKey
    | SubmitTailscale
    | GotTailscaleUpdateResult Bool (Result ApiError Int)
    | ToggleCellEnabled
    | UpdateCellDevice String
    | UpdateCellApn String
    | UpdateCellMtu String
    | UpdateCellMetric String
    | SubmitCellular
    | GotCellularUpdateResult Bool (Result ApiError Int)
      -- Wi-Fi Networks & Ports
    | RefreshNetworks
    | OpenNewNetworkForm String
    | OpenEditNetworkForm NetworkSummary
    | CancelNetworkForm
    | UpdateNetworkKind String
    | UpdateNetworkName String
    | UpdateNetworkSecurity String
    | UpdateNetworkPassphrase String
    | UpdateNetworkRadiusServer String
    | UpdateNetworkRadiusPort String
    | UpdateNetworkRadiusSecret String
    | UpdateNetworkTxpower String
    | UpdateNetworkTxpowerDbm String
    | ToggleNetworkBand String
    | UpdateNetworkVlan String
    | ToggleNetworkIsolate
    | ToggleNetworkInternet
    | ToggleNetworkMdnsReflect
    | ToggleNetworkAllowFromMain
    | SubmitNetworkForm
    | GotSaveNetworkResult (Result ApiError ( Int, String ))
    | AskDeleteNetwork String
    | CancelDeleteNetwork
    | ConfirmDeleteNetwork String
    | GotDeleteNetworkResult String (Result ApiError Int)
    | AssignNetworkPort String String String
    | UpdateManualPortName String String
    | UpdateManualPortNetwork String String
    | SubmitManualPort String
    | GotAssignPortResult String String (Maybe String) (Result ApiError Int)
      -- Fabric & Backhaul
    | RefreshFabric
    | ApproveWire String
    | GotApproveWireResult String (Result ApiError (Maybe Int))
    | AskRevokeWire String
    | CancelRevokeWire
    | ConfirmRevokeWire String
    | GotRevokeWireResult String (Result ApiError (Maybe Int))
    | OpenArmPort String
    | UpdateArmPortName String
    | UpdateArmPortDuration String
    | CancelArmPort
    | SubmitArmPort
    | GotArmPortResult String String (Result ApiError String)
    | ToggleMeshing Bool
    | GotMeshingResult Bool (Result ApiError Int)
      -- RF & Roaming
    | RefreshRf
    | ReplanRf Bool
    | GotRfReplanResult Bool (Result ApiError RfPlan)
      -- Upgrades
    | RefreshUpgrades
    | PollUpgrades Time.Posix
    | UpdateUpgradeRelease String
    | UpdateUpgradeAsuUrl String
    | UpdateUpgradePackages String
    | SubmitStartUpgrade
    | GotStartUpgradeResult (Result ApiError UpgradeRun)
    | AbortUpgrade String
    | GotAbortUpgradeResult String (Result ApiError Bool)
      -- Health & Alerts
    | RefreshHealth
    | ToggleShowAckedAlerts
    | AckAlert Int
    | AckAllAlerts
    | GotAckAlertsResult (Result ApiError Int)
    | CollectTelemetry
      -- Cluster
    | RefreshCluster
    | StepDownLeader
    | GotStepDownResult (Result ApiError ())
    | AskRemoveMember Int (Maybe String)
    | UpdateRemoveHeadId String
    | CancelRemoveMember
    | ConfirmRemoveMember
    | GotRemoveMemberResult Int (Result ApiError ClusterStatus)
    | UpdateAddNodeId String
    | UpdateAddPubkey String
    | UpdateAddMgmtEndpoint String
    | UpdateAddRaftAddr String
    | UpdateAddHttpAddr String
    | SubmitAddMember
    | GotAddMemberResult (Result ApiError ClusterStatus)
    | UpdatePromoteVoterIds String
    | SubmitPromoteVoters
    | GotPromoteVotersResult (Result ApiError ClusterStatus)



-- UPDATE


update : Msg -> Model -> ( Model, Cmd Msg )
update msg model =
    case msg of
        NoOp ->
            ( model, Cmd.none )

        DismissFeedback ->
            ( { model | feedback = Nothing }, Cmd.none )

        SelectTab tab ->
            let
                nextModel =
                    { model
                        | activeTab = tab
                        , confirmRollbackGen = Nothing
                        , confirmRevokeWire = Nothing
                        , confirmRemoveMember = Nothing
                        , confirmDeleteNetwork = Nothing
                    }

                ( refreshedModel, cmd ) =
                    loadTabData tab nextModel
            in
            ( refreshedModel, cmd )

        ToggleExpertMode ->
            let
                nextExpert =
                    not model.expertMode

                nextTab =
                    if not nextExpert && isExpertOnlyTab model.activeTab then
                        OverviewTab

                    else
                        model.activeTab
            in
            ( { model
                | expertMode = nextExpert
                , activeTab = nextTab
                , confirmRollbackGen = Nothing
                , confirmRevokeWire = Nothing
                , confirmRemoveMember = Nothing
                , confirmDeleteNetwork = Nothing
              }
            , Cmd.none
            )

        OpenAlertsBadge ->
            let
                nextModel =
                    { model
                        | expertMode = True
                        , activeTab = HealthTab
                        , confirmRollbackGen = Nothing
                        , confirmRevokeWire = Nothing
                        , confirmRemoveMember = Nothing
                        , confirmDeleteNetwork = Nothing
                    }
            in
            loadTabData HealthTab nextModel

        RetryStatus ->
            ( { model
                | status = Loading
                , inFlight = model.inFlight + 1
                , feedback = Nothing
              }
            , fetchStatus SyncAll
            )

        SelectWire wireId ->
            let
                nextBase =
                    { model
                        | selectedWire = wireId
                        , tsLive = Loading
                        , inFlight = model.inFlight + 1
                    }

                synced =
                    case model.status of
                        Loaded snap ->
                            syncForms SyncAll snap nextBase

                        _ ->
                            nextBase
            in
            ( synced, fetchTailscale wireId )

        GotStatus syncMode result ->
            let
                decModel =
                    decInFlight model
            in
            case result of
                Err err ->
                    let
                        nextStatus =
                            case decModel.status of
                                Loaded s ->
                                    Loaded s

                                _ ->
                                    Failed (formatApiError "Status" err)
                    in
                    ( { decModel
                        | status = nextStatus
                        , feedback = Just (Feedback FeedbackErr (formatApiError "Loading status" err))
                      }
                    , Cmd.none
                    )

                Ok snap ->
                    let
                        enteringConfigured =
                            not decModel.formsInitialized && snap.generation /= Nothing

                        resetToSetup =
                            snap.generation == Nothing

                        base =
                            { decModel
                                | status = Loaded snap
                                , formsInitialized =
                                    if resetToSetup then
                                        False

                                    else
                                        True
                            }

                        synced =
                            if resetToSetup then
                                base

                            else if enteringConfigured then
                                syncForms SyncAll snap base

                            else
                                syncForms syncMode snap base

                        initialCmds =
                            if enteringConfigured then
                                [ fetchIntentHistory
                                , fetchTailscale synced.selectedWire
                                , fetchFabric
                                , fetchNetworks
                                , fetchAlerts synced.showAckedAlerts
                                , fetchCluster
                                ]

                            else
                                []

                        configuredModel =
                            if enteringConfigured then
                                { synced
                                    | intentHistory = Loading
                                    , tsLive = Loading
                                    , fabric = Loading
                                    , networks = Loading
                                    , alerts = Loading
                                    , cluster = Loading
                                    , inFlight = synced.inFlight + List.length initialCmds
                                }

                            else
                                synced
                    in
                    ( configuredModel, Cmd.batch initialCmds )

        GotNetworks result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok snap ->
                    ( { m | networks = Loaded snap }, Cmd.none )

                Err err ->
                    ( { m | networks = Failed (formatApiError "Wi-Fi networks" err) }, Cmd.none )

        GotIntentHistory result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok list ->
                    ( { m | intentHistory = Loaded list }, Cmd.none )

                Err err ->
                    ( { m | intentHistory = Failed (formatApiError "Intent history" err) }, Cmd.none )

        GotTailscale result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok live ->
                    ( { m | tsLive = Loaded live }, Cmd.none )

                Err err ->
                    ( { m | tsLive = Failed (formatApiError "Tailscale status" err) }, Cmd.none )

        GotFabric result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok fab ->
                    ( { m | fabric = Loaded fab }, Cmd.none )

                Err err ->
                    ( { m | fabric = Failed (formatApiError "Fabric status" err) }, Cmd.none )

        GotBackhaul result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok bh ->
                    ( { m | backhaul = Loaded bh }, Cmd.none )

                Err err ->
                    ( { m | backhaul = Failed (formatApiError "Backhaul status" err) }, Cmd.none )

        GotRf result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok rf ->
                    ( { m | rf = Loaded rf }, Cmd.none )

                Err err ->
                    ( { m | rf = Failed (formatApiError "RF status" err) }, Cmd.none )

        GotUpgrades result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok runs ->
                    ( { m | upgrades = Loaded runs }, Cmd.none )

                Err err ->
                    ( { m | upgrades = Failed (formatApiError "Upgrades" err) }, Cmd.none )

        GotUpgradesPoll result ->
            case result of
                Ok runs ->
                    ( { model | upgrades = Loaded runs }, Cmd.none )

                Err _ ->
                    ( model, Cmd.none )

        GotAlerts fetchedAll result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok items ->
                    let
                        unacked =
                            items |> List.filter (not << .acked) |> List.length

                        nextCount =
                            if fetchedAll || not m.showAckedAlerts then
                                unacked

                            else
                                m.activeAlertCount
                    in
                    ( { m
                        | alerts = Loaded items
                        , activeAlertCount = nextCount
                      }
                    , Cmd.none
                    )

                Err err ->
                    ( { m | alerts = Failed (formatApiError "Alerts" err) }, Cmd.none )

        GotTelemetry result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok payload ->
                    let
                        unacked =
                            payload.alerts |> List.filter (not << .acked) |> List.length
                    in
                    ( { m
                        | telemetry = Loaded payload
                        , activeAlertCount = unacked
                      }
                    , Cmd.none
                    )

                Err err ->
                    ( { m | telemetry = Failed (formatApiError "Telemetry" err) }, Cmd.none )

        GotCluster result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok st ->
                    ( { m | cluster = Loaded st }, Cmd.none )

                Err err ->
                    ( { m | cluster = Failed (formatApiError "Cluster status" err) }, Cmd.none )

        -- Setup form
        UpdateSetupRouterName v ->
            ( updateSetup (\f -> { f | routerName = v }) model, Cmd.none )

        UpdateSetupSiteName v ->
            ( updateSetup (\f -> { f | siteName = v }) model, Cmd.none )

        UpdateSetupCountry v ->
            ( updateSetup (\f -> { f | country = v }) model, Cmd.none )

        UpdateSetupLanCidr v ->
            ( updateSetup (\f -> { f | lanCidr = v }) model, Cmd.none )

        UpdateSetupWanPort v ->
            ( updateSetup (\f -> { f | wanPort = v }) model, Cmd.none )

        UpdateSetupApSsid v ->
            ( updateSetup (\f -> { f | apSsid = v }) model, Cmd.none )

        UpdateSetupApPassphrase v ->
            ( updateSetup (\f -> { f | apPassphrase = v }) model, Cmd.none )

        UpdateSetupApSecurity v ->
            ( updateSetup (\f -> { f | apSecurity = v }) model, Cmd.none )

        UpdateSetupCellDevice v ->
            ( updateSetup (\f -> { f | cellularDevice = v }) model, Cmd.none )

        UpdateSetupCellApn v ->
            ( updateSetup (\f -> { f | cellularApn = v }) model, Cmd.none )

        ToggleSetupTsEnabled ->
            ( updateSetup (\f -> { f | tsEnabled = not f.tsEnabled }) model, Cmd.none )

        UpdateSetupTsKey v ->
            ( updateSetup (\f -> { f | tsAuthKey = v }) model, Cmd.none )

        UpdateSetupTsDomain v ->
            ( updateSetup (\f -> { f | tsDomain = v }) model, Cmd.none )

        ToggleSetupTsExit ->
            ( updateSetup (\f -> { f | tsExitNode = not f.tsExitNode }) model, Cmd.none )

        ToggleSetupTsRoutes ->
            ( updateSetup (\f -> { f | tsAcceptRoutes = not f.tsAcceptRoutes }) model, Cmd.none )

        ToggleSetupTsSsh ->
            ( updateSetup (\f -> { f | tsSsh = not f.tsSsh }) model, Cmd.none )

        SubmitSetup ->
            ( { model
                | inFlight = model.inFlight + 1
                , feedback = Just (Feedback FeedbackInfo "Initializing router…")
              }
            , submitSetup model.setupForm
            )

        GotSetupResult result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok gen ->
                    ( { m
                        | setupForm =
                            let
                                sf =
                                    m.setupForm
                            in
                            { sf | apPassphrase = "", tsAuthKey = "" }
                        , inFlight = m.inFlight + 1
                        , feedback = Just (Feedback FeedbackOk ("Initialized router (gen " ++ String.fromInt gen ++ ")."))
                      }
                    , fetchStatus SyncAll
                    )

                Err err ->
                    ( { m | feedback = Just (Feedback FeedbackErr (formatApiError "Setup" err)) }
                    , Cmd.none
                    )

        -- Overview actions
        RefreshOverview ->
            let
                cmds =
                    [ fetchStatus SyncNone
                    , fetchFabric
                    , fetchNetworks
                    , fetchIntentHistory
                    , fetchTailscale model.selectedWire
                    ]
            in
            ( { model
                | inFlight = model.inFlight + List.length cmds
                , tsLive = Loading
              }
            , Cmd.batch cmds
            )

        RefreshIntentHistory ->
            ( { model
                | inFlight = model.inFlight + 1
                , intentHistory = Loading
              }
            , fetchIntentHistory
            )

        AskRollback gen ->
            ( { model | confirmRollbackGen = Just gen }, Cmd.none )

        CancelRollback ->
            ( { model | confirmRollbackGen = Nothing }, Cmd.none )

        ConfirmRollback gen ->
            ( { model
                | confirmRollbackGen = Nothing
                , inFlight = model.inFlight + 1
                , feedback = Just (Feedback FeedbackInfo ("Rolling back to gen " ++ String.fromInt gen ++ "…"))
              }
            , submitRollback gen
            )

        GotRollbackResult targetGen result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok newGen ->
                    ( { m
                        | inFlight = m.inFlight + 2
                        , feedback =
                            Just
                                (Feedback FeedbackOk
                                    ("Rolled back to gen "
                                        ++ String.fromInt targetGen
                                        ++ " (new gen "
                                        ++ String.fromInt newGen
                                        ++ ")."
                                    )
                                )
                      }
                    , Cmd.batch [ fetchStatus SyncAll, fetchIntentHistory ]
                    )

                Err err ->
                    ( { m | feedback = Just (Feedback FeedbackErr (formatApiError "Rollback" err)) }
                    , Cmd.none
                    )

        ScanWifi ->
            ( { model
                | inFlight = model.inFlight + 1
                , feedback = Just (Feedback FeedbackInfo "Scanning nearby Wi-Fi networks…")
              }
            , scanWifi model.selectedWire
            )

        GotWifiScan result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok nets ->
                    let
                        suffix =
                            if List.length nets == 1 then
                                ""

                            else
                                "s"
                    in
                    ( { m
                        | scannedNetworks = Just nets
                        , feedback =
                            Just
                                (Feedback FeedbackOk
                                    ("Found " ++ String.fromInt (List.length nets) ++ " network" ++ suffix ++ ".")
                                )
                      }
                    , Cmd.none
                    )

                Err err ->
                    ( { m | feedback = Just (Feedback FeedbackErr (formatApiError "Wi-Fi scan" err)) }
                    , Cmd.none
                    )

        PickWifiNetwork net ->
            let
                key =
                    networkKey net

                jf =
                    model.joinForm
            in
            ( { model
                | joinForm =
                    { jf
                        | ssid = net.ssid
                        , band = net.band
                        , security = net.security
                        , bssid = Maybe.withDefault "" net.bssid
                        , passphrase = ""
                        , selectedKey = key
                    }
              }
            , Cmd.none
            )

        UpdateJoinSsid v ->
            ( updateJoin (\f -> { f | ssid = v }) model, Cmd.none )

        UpdateJoinBand v ->
            ( updateJoin (\f -> { f | band = v }) model, Cmd.none )

        UpdateJoinSecurity v ->
            ( updateJoin
                (\f ->
                    { f
                        | security = v
                        , passphrase =
                            if v == "none" then
                                ""

                            else
                                f.passphrase
                    }
                )
                model
            , Cmd.none
            )

        UpdateJoinPassphrase v ->
            ( updateJoin (\f -> { f | passphrase = v }) model, Cmd.none )

        UpdateJoinBssid v ->
            ( updateJoin (\f -> { f | bssid = v }) model, Cmd.none )

        ToggleJoinUntrusted ->
            ( updateJoin (\f -> { f | untrusted = not f.untrusted }) model, Cmd.none )

        ToggleJoinPortal ->
            ( updateJoin (\f -> { f | captivePortal = not f.captivePortal }) model, Cmd.none )

        ClearJoinForm ->
            ( { model | joinForm = initialJoinForm }, Cmd.none )

        SubmitJoinWifi ->
            let
                ssid =
                    String.trim model.joinForm.ssid
            in
            ( { model
                | inFlight = model.inFlight + 1
                , feedback = Just (Feedback FeedbackInfo ("Joining " ++ ssid ++ "…"))
              }
            , submitJoinWifi model.selectedWire model.joinForm
            )

        GotJoinResult ssid result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok gen ->
                    ( { m
                        | joinForm =
                            let
                                jf =
                                    m.joinForm
                            in
                            { jf | passphrase = "" }
                        , inFlight = m.inFlight + 2
                        , feedback = Just (Feedback FeedbackOk ("Applied " ++ ssid ++ " (gen " ++ String.fromInt gen ++ ")."))
                      }
                    , Cmd.batch [ fetchStatus SyncNone, fetchIntentHistory ]
                    )

                Err err ->
                    ( { m | feedback = Just (Feedback FeedbackErr (formatApiError "Join Wi-Fi" err)) }
                    , Cmd.none
                    )

        ToggleCaptivePortal wireId name enabled ->
            let
                verb =
                    if enabled then
                        "Enabling"

                    else
                        "Disabling"
            in
            ( { model
                | inFlight = model.inFlight + 1
                , feedback = Just (Feedback FeedbackInfo (verb ++ " captive portal mode…"))
              }
            , submitCaptivePortal wireId name enabled
            )

        GotCaptivePortalResult enabled result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok gen ->
                    let
                        stateText =
                            if enabled then
                                "enabled"

                            else
                                "disabled"
                    in
                    ( { m
                        | inFlight = m.inFlight + 2
                        , feedback =
                            Just
                                (Feedback FeedbackOk
                                    ("Captive portal mode " ++ stateText ++ " (gen " ++ String.fromInt gen ++ ").")
                                )
                      }
                    , Cmd.batch [ fetchStatus SyncNone, fetchIntentHistory ]
                    )

                Err err ->
                    ( { m | feedback = Just (Feedback FeedbackErr (formatApiError "Captive portal toggle" err)) }
                    , Cmd.none
                    )

        RefreshTailscale ->
            ( { model
                | inFlight = model.inFlight + 1
                , tsLive = Loading
              }
            , fetchTailscale model.selectedWire
            )

        ToggleTsEnabled ->
            ( updateTs (\f -> { f | enabled = not f.enabled }) model, Cmd.none )

        UpdateTsAuthKey v ->
            ( updateTs (\f -> { f | authKey = v }) model, Cmd.none )

        UpdateTsDomain v ->
            ( updateTs (\f -> { f | domain = v }) model, Cmd.none )

        ToggleTsExit ->
            ( updateTs (\f -> { f | exitNode = not f.exitNode }) model, Cmd.none )

        ToggleTsRoutes ->
            ( updateTs (\f -> { f | acceptRoutes = not f.acceptRoutes }) model, Cmd.none )

        ToggleTsSsh ->
            ( updateTs (\f -> { f | ssh = not f.ssh }) model, Cmd.none )

        ToggleTsClearKey ->
            ( updateTs
                (\f ->
                    let
                        nextClear =
                            not f.clearKey
                    in
                    { f
                        | clearKey = nextClear
                        , authKey =
                            if nextClear then
                                ""

                            else
                                f.authKey
                    }
                )
                model
            , Cmd.none
            )

        SubmitTailscale ->
            let
                msgText =
                    if model.tsForm.enabled then
                        "Applying Tailscale settings…"

                    else
                        "Disabling Tailscale…"
            in
            ( { model
                | inFlight = model.inFlight + 1
                , feedback = Just (Feedback FeedbackInfo msgText)
              }
            , submitTailscale model.tsForm
            )

        GotTailscaleUpdateResult enabled result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok gen ->
                    let
                        labelText =
                            if enabled then
                                "updated"

                            else
                                "disabled"
                    in
                    ( { m
                        | tsForm =
                            let
                                tf =
                                    m.tsForm
                            in
                            { tf | authKey = "", clearKey = False }
                        , inFlight = m.inFlight + 3
                        , feedback =
                            Just
                                (Feedback FeedbackOk
                                    ("Tailscale " ++ labelText ++ " (gen " ++ String.fromInt gen ++ ").")
                                )
                      }
                    , Cmd.batch
                        [ fetchStatus SyncTailscale
                        , fetchTailscale m.selectedWire
                        , fetchIntentHistory
                        ]
                    )

                Err err ->
                    ( { m | feedback = Just (Feedback FeedbackErr (formatApiError "Tailscale update" err)) }
                    , Cmd.none
                    )

        ToggleCellEnabled ->
            ( updateCell (\f -> { f | enabled = not f.enabled }) model, Cmd.none )

        UpdateCellDevice v ->
            ( updateCell (\f -> { f | device = v }) model, Cmd.none )

        UpdateCellApn v ->
            ( updateCell (\f -> { f | apn = v }) model, Cmd.none )

        UpdateCellMtu v ->
            ( updateCell (\f -> { f | mtu = v }) model, Cmd.none )

        UpdateCellMetric v ->
            ( updateCell (\f -> { f | metric = v }) model, Cmd.none )

        SubmitCellular ->
            let
                msgText =
                    if model.cellForm.enabled then
                        "Applying cellular uplink…"

                    else
                        "Removing cellular uplink…"
            in
            ( { model
                | inFlight = model.inFlight + 1
                , feedback = Just (Feedback FeedbackInfo msgText)
              }
            , submitCellular model.selectedWire model.cellForm
            )

        GotCellularUpdateResult enabled result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok gen ->
                    let
                        verb =
                            if enabled then
                                "updated"

                            else
                                "removed"
                    in
                    ( { m
                        | inFlight = m.inFlight + 2
                        , feedback =
                            Just
                                (Feedback FeedbackOk
                                    ("Cellular uplink " ++ verb ++ " (gen " ++ String.fromInt gen ++ ").")
                                )
                      }
                    , Cmd.batch [ fetchStatus SyncCellular, fetchIntentHistory ]
                    )

                Err err ->
                    ( { m | feedback = Just (Feedback FeedbackErr (formatApiError "Cellular update" err)) }
                    , Cmd.none
                    )

        -- Wi-Fi Networks & Ports
        RefreshNetworks ->
            ( { model
                | inFlight = model.inFlight + 1
                , networks = keepLoadedOrLoading model.networks
              }
            , fetchNetworks
            )

        OpenNewNetworkForm kind ->
            ( { model
                | networkForm = Just (networkFormForKind kind)
                , confirmDeleteNetwork = Nothing
              }
            , Cmd.none
            )

        OpenEditNetworkForm net ->
            let
                kind =
                    normalizeNetworkKind net.kind

                preset =
                    if List.member net.txpower [ "auto", "low", "medium", "high" ] then
                        net.txpower

                    else
                        "auto"

                radPort =
                    case net.radiusPort of
                        Just p ->
                            String.fromInt p

                        Nothing ->
                            if isEnterpriseSecurity net.security then
                                "1812"

                            else
                                ""
            in
            ( { model
                | networkForm =
                    Just
                        { originalName = Just net.name
                        , kind = kind
                        , name = net.name
                        , security = net.security
                        , passphrase = ""
                        , hasPassphrase = net.hasPassphrase
                        , radiusServer = Maybe.withDefault "" net.radiusServer
                        , radiusPort = radPort
                        , radiusSecret = ""
                        , hasRadiusSecret = net.hasRadiusSecret
                        , txpower = preset
                        , txpowerDbm = net.txpowerDbm |> Maybe.map String.fromInt |> Maybe.withDefault ""
                        , vlan =
                            if net.vlan > 0 then
                                String.fromInt net.vlan

                            else
                                ""
                        , bands = net.bands
                        , isolate = net.isolate
                        , internet = net.internet
                        , mdnsReflect =
                            if kind == "guest" then
                                False

                            else
                                net.mdnsReflect
                        , allowFromMain = net.allowFromMain
                        }
                , confirmDeleteNetwork = Nothing
              }
            , Cmd.none
            )

        CancelNetworkForm ->
            ( { model | networkForm = Nothing }, Cmd.none )

        UpdateNetworkKind rawKind ->
            let
                nextKind =
                    normalizeNetworkKind rawKind

                policy =
                    defaultPolicyForKind nextKind
            in
            ( updateNetworkForm
                (\f ->
                    if f.kind == nextKind then
                        f

                    else
                        { f
                            | kind = nextKind
                            , internet = policy.internet
                            , mdnsReflect = policy.mdnsReflect
                            , allowFromMain = policy.allowFromMain
                            , isolate = policy.isolate
                        }
                )
                model
            , Cmd.none
            )

        UpdateNetworkName v ->
            ( updateNetworkForm (\f -> { f | name = v }) model, Cmd.none )

        UpdateNetworkSecurity v ->
            ( updateNetworkForm
                (\f ->
                    { f
                        | security = v
                        , passphrase =
                            if isPskSecurity v then
                                f.passphrase

                            else
                                ""
                        , radiusSecret =
                            if isEnterpriseSecurity v then
                                f.radiusSecret

                            else
                                ""
                        , radiusPort =
                            if isEnterpriseSecurity v && String.isEmpty (String.trim f.radiusPort) then
                                "1812"

                            else
                                f.radiusPort
                    }
                )
                model
            , Cmd.none
            )

        UpdateNetworkPassphrase v ->
            ( updateNetworkForm (\f -> { f | passphrase = v }) model, Cmd.none )

        UpdateNetworkRadiusServer v ->
            ( updateNetworkForm (\f -> { f | radiusServer = v }) model, Cmd.none )

        UpdateNetworkRadiusPort v ->
            ( updateNetworkForm (\f -> { f | radiusPort = v }) model, Cmd.none )

        UpdateNetworkRadiusSecret v ->
            ( updateNetworkForm (\f -> { f | radiusSecret = v }) model, Cmd.none )

        UpdateNetworkTxpower v ->
            ( updateNetworkForm (\f -> { f | txpower = v, txpowerDbm = "" }) model, Cmd.none )

        UpdateNetworkTxpowerDbm v ->
            ( updateNetworkForm (\f -> { f | txpowerDbm = v }) model, Cmd.none )

        ToggleNetworkBand band ->
            ( updateNetworkForm
                (\f ->
                    let
                        nextBands =
                            if List.member band f.bands then
                                List.filter (\b -> b /= band) f.bands

                            else
                                [ "2g", "5g", "6g" ]
                                    |> List.filter (\b -> b == band || List.member b f.bands)
                    in
                    { f | bands = nextBands }
                )
                model
            , Cmd.none
            )

        UpdateNetworkVlan v ->
            ( updateNetworkForm (\f -> { f | vlan = v }) model, Cmd.none )

        ToggleNetworkIsolate ->
            ( updateNetworkForm (\f -> { f | isolate = not f.isolate }) model, Cmd.none )

        ToggleNetworkInternet ->
            ( updateNetworkForm (\f -> { f | internet = not f.internet }) model, Cmd.none )

        ToggleNetworkMdnsReflect ->
            ( updateNetworkForm
                (\f ->
                    { f
                        | mdnsReflect =
                            if normalizeNetworkKind f.kind == "guest" then
                                False

                            else
                                not f.mdnsReflect
                    }
                )
                model
            , Cmd.none
            )

        ToggleNetworkAllowFromMain ->
            ( updateNetworkForm (\f -> { f | allowFromMain = not f.allowFromMain }) model, Cmd.none )

        SubmitNetworkForm ->
            case model.networkForm of
                Nothing ->
                    ( model, Cmd.none )

                Just form ->
                    case validateNetworkForm form of
                        Err errMsg ->
                            ( { model | feedback = Just (Feedback FeedbackErr errMsg) }
                            , Cmd.none
                            )

                        Ok () ->
                            ( { model
                                | inFlight = model.inFlight + 1
                                , feedback = Just (Feedback FeedbackInfo ("Saving Wi-Fi network " ++ String.trim form.name ++ "…"))
                              }
                            , submitSaveNetwork form
                            )

        GotSaveNetworkResult result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok ( gen, savedName ) ->
                    ( { m
                        | networkForm = Nothing
                        , inFlight = m.inFlight + 3
                        , feedback =
                            Just
                                (Feedback FeedbackOk
                                    ("Saved Wi-Fi network " ++ savedName ++ " (gen " ++ String.fromInt gen ++ ").")
                                )
                      }
                    , Cmd.batch [ fetchNetworks, fetchStatus SyncNone, fetchIntentHistory ]
                    )

                Err err ->
                    ( { m | feedback = Just (Feedback FeedbackErr (formatApiError "Save Wi-Fi network" err)) }
                    , Cmd.none
                    )

        AskDeleteNetwork netName ->
            ( { model | confirmDeleteNetwork = Just netName }, Cmd.none )

        CancelDeleteNetwork ->
            ( { model | confirmDeleteNetwork = Nothing }, Cmd.none )

        ConfirmDeleteNetwork netName ->
            ( { model
                | confirmDeleteNetwork = Nothing
                , inFlight = model.inFlight + 1
                , feedback = Just (Feedback FeedbackInfo ("Deleting Wi-Fi network " ++ netName ++ "…"))
              }
            , submitDeleteNetwork netName
            )

        GotDeleteNetworkResult netName result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok gen ->
                    ( { m
                        | inFlight = m.inFlight + 3
                        , feedback =
                            Just
                                (Feedback FeedbackOk
                                    ("Deleted Wi-Fi network " ++ netName ++ " (gen " ++ String.fromInt gen ++ ").")
                                )
                      }
                    , Cmd.batch [ fetchNetworks, fetchStatus SyncNone, fetchIntentHistory ]
                    )

                Err err ->
                    ( { m | feedback = Just (Feedback FeedbackErr (formatApiError "Delete Wi-Fi network" err)) }
                    , Cmd.none
                    )

        AssignNetworkPort wireId portName chosen ->
            let
                trimmed =
                    String.trim chosen

                maybeNet =
                    if String.isEmpty trimmed then
                        Nothing

                    else
                        Just trimmed
            in
            ( { model
                | inFlight = model.inFlight + 1
                , feedback =
                    Just
                        (Feedback FeedbackInfo
                            (case maybeNet of
                                Just n ->
                                    "Assigning " ++ portName ++ " to " ++ n ++ "…"

                                Nothing ->
                                    "Clearing assignment for " ++ portName ++ "…"
                            )
                        )
              }
            , submitAssignNetworkPort wireId portName maybeNet
            )

        UpdateManualPortName wireId v ->
            ( { model | manualPortInputs = Dict.insert wireId v model.manualPortInputs }, Cmd.none )

        UpdateManualPortNetwork wireId v ->
            ( { model | manualPortNetworks = Dict.insert wireId v model.manualPortNetworks }, Cmd.none )

        SubmitManualPort wireId ->
            let
                portName =
                    Dict.get wireId model.manualPortInputs
                        |> Maybe.withDefault ""
                        |> String.trim

                chosen =
                    Dict.get wireId model.manualPortNetworks
                        |> Maybe.withDefault ""
                        |> String.trim

                maybeNet =
                    if String.isEmpty chosen then
                        Nothing

                    else
                        Just chosen
            in
            if String.isEmpty portName then
                ( { model | feedback = Just (Feedback FeedbackErr "Port name is required.") }
                , Cmd.none
                )

            else
                ( { model
                    | inFlight = model.inFlight + 1
                    , feedback = Just (Feedback FeedbackInfo ("Updating port " ++ portName ++ "…"))
                  }
                , submitAssignNetworkPort wireId portName maybeNet
                )

        GotAssignPortResult wireId portName maybeNet result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok gen ->
                    let
                        msgText =
                            case maybeNet of
                                Just n ->
                                    "Assigned " ++ portName ++ " to " ++ n ++ " (gen " ++ String.fromInt gen ++ ")."

                                Nothing ->
                                    "Cleared port " ++ portName ++ " assignment (gen " ++ String.fromInt gen ++ ")."
                    in
                    ( { m
                        | manualPortInputs = Dict.remove wireId m.manualPortInputs
                        , inFlight = m.inFlight + 3
                        , feedback = Just (Feedback FeedbackOk msgText)
                      }
                    , Cmd.batch [ fetchNetworks, fetchStatus SyncNone, fetchIntentHistory ]
                    )

                Err err ->
                    ( { m
                        | inFlight = m.inFlight + 1
                        , feedback = Just (Feedback FeedbackErr (formatApiError "Assign port" err))
                      }
                    , fetchNetworks
                    )

        -- Fabric & Backhaul
        RefreshFabric ->
            ( { model
                | inFlight = model.inFlight + 2
                , fabric =
                    case model.fabric of
                        Loaded f ->
                            Loaded f

                        _ ->
                            Loading
                , backhaul =
                    case model.backhaul of
                        Loaded b ->
                            Loaded b

                        _ ->
                            Loading
              }
            , Cmd.batch [ fetchFabric, fetchBackhaul ]
            )

        ApproveWire wireId ->
            ( { model
                | inFlight = model.inFlight + 1
                , feedback = Just (Feedback FeedbackInfo ("Approving WIRE " ++ wireId ++ "…"))
              }
            , submitWireAction "/api/wires/approve" wireId (GotApproveWireResult wireId)
            )

        GotApproveWireResult wireId result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok maybeVer ->
                    let
                        verSuffix =
                            case maybeVer of
                                Just v ->
                                    " (wires v" ++ String.fromInt v ++ ")"

                                Nothing ->
                                    ""
                    in
                    ( { m
                        | inFlight = m.inFlight + 3
                        , feedback = Just (Feedback FeedbackOk ("Approved WIRE " ++ wireId ++ verSuffix ++ "."))
                      }
                    , Cmd.batch [ fetchFabric, fetchStatus SyncNone, fetchNetworks ]
                    )

                Err err ->
                    ( { m | feedback = Just (Feedback FeedbackErr (formatApiError "Approve WIRE" err)) }
                    , Cmd.none
                    )

        AskRevokeWire wireId ->
            ( { model | confirmRevokeWire = Just wireId, armPortForm = Nothing }, Cmd.none )

        CancelRevokeWire ->
            ( { model | confirmRevokeWire = Nothing }, Cmd.none )

        ConfirmRevokeWire wireId ->
            ( { model
                | confirmRevokeWire = Nothing
                , inFlight = model.inFlight + 1
                , feedback = Just (Feedback FeedbackInfo ("Revoking WIRE " ++ wireId ++ "…"))
              }
            , submitWireAction "/api/wires/revoke" wireId (GotRevokeWireResult wireId)
            )

        GotRevokeWireResult wireId result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok maybeVer ->
                    let
                        verSuffix =
                            case maybeVer of
                                Just v ->
                                    " (wires v" ++ String.fromInt v ++ ")"

                                Nothing ->
                                    ""
                    in
                    ( { m
                        | inFlight = m.inFlight + 3
                        , feedback = Just (Feedback FeedbackOk ("Revoked WIRE " ++ wireId ++ verSuffix ++ "."))
                      }
                    , Cmd.batch [ fetchFabric, fetchStatus SyncNone, fetchNetworks ]
                    )

                Err err ->
                    ( { m | feedback = Just (Feedback FeedbackErr (formatApiError "Revoke WIRE" err)) }
                    , Cmd.none
                    )

        OpenArmPort wireId ->
            ( { model
                | confirmRevokeWire = Nothing
                , armPortForm = Just { wireId = wireId, portName = "", durationS = "60" }
              }
            , Cmd.none
            )

        UpdateArmPortName v ->
            ( { model | armPortForm = Maybe.map (\f -> { f | portName = v }) model.armPortForm }, Cmd.none )

        UpdateArmPortDuration v ->
            ( { model | armPortForm = Maybe.map (\f -> { f | durationS = v }) model.armPortForm }, Cmd.none )

        CancelArmPort ->
            ( { model | armPortForm = Nothing }, Cmd.none )

        SubmitArmPort ->
            case model.armPortForm of
                Nothing ->
                    ( model, Cmd.none )

                Just af ->
                    let
                        portText =
                            String.trim af.portName
                    in
                    if String.isEmpty portText then
                        ( { model | feedback = Just (Feedback FeedbackErr "Port name is required to arm a port.") }
                        , Cmd.none
                        )

                    else
                        ( { model
                            | inFlight = model.inFlight + 1
                            , feedback = Just (Feedback FeedbackInfo ("Arming " ++ portText ++ " on " ++ af.wireId ++ "…"))
                          }
                        , submitArmPort af
                        )

        GotArmPortResult wireId portName result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok _ ->
                    ( { m
                        | armPortForm = Nothing
                        , feedback = Just (Feedback FeedbackOk ("Armed port " ++ portName ++ " on " ++ wireId ++ "."))
                      }
                    , Cmd.none
                    )

                Err err ->
                    ( { m | feedback = Just (Feedback FeedbackErr (formatApiError "Arm port" err)) }
                    , Cmd.none
                    )

        ToggleMeshing enabled ->
            let
                verb =
                    if enabled then
                        "Enabling"

                    else
                        "Disabling"
            in
            ( { model
                | inFlight = model.inFlight + 1
                , feedback = Just (Feedback FeedbackInfo (verb ++ " wireless meshing…"))
              }
            , submitMeshing enabled
            )

        GotMeshingResult enabled result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok gen ->
                    let
                        stateText =
                            if enabled then
                                "enabled"

                            else
                                "disabled"
                    in
                    ( { m
                        | inFlight = m.inFlight + 3
                        , feedback =
                            Just
                                (Feedback FeedbackOk
                                    ("Wireless meshing " ++ stateText ++ " (gen " ++ String.fromInt gen ++ ").")
                                )
                      }
                    , Cmd.batch [ fetchBackhaul, fetchStatus SyncNone, fetchIntentHistory ]
                    )

                Err err ->
                    ( { m | feedback = Just (Feedback FeedbackErr (formatApiError "Meshing update" err)) }
                    , Cmd.none
                    )

        -- RF & Roaming
        RefreshRf ->
            ( { model
                | inFlight = model.inFlight + 1
                , rf =
                    case model.rf of
                        Loaded r ->
                            Loaded r

                        _ ->
                            Loading
              }
            , fetchRf
            )

        ReplanRf force ->
            let
                labelText =
                    if force then
                        "Force re-planning RF channels…"

                    else
                        "Re-planning RF channels…"
            in
            ( { model
                | inFlight = model.inFlight + 1
                , feedback = Just (Feedback FeedbackInfo labelText)
              }
            , submitRfReplan force
            )

        GotRfReplanResult force result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok plan ->
                    let
                        prefix =
                            if force then
                                "Force re-planned RF"

                            else
                                "Re-planned RF"
                    in
                    ( { m
                        | inFlight = m.inFlight + 1
                        , feedback =
                            Just
                                (Feedback FeedbackOk
                                    (prefix ++ " (plan v" ++ String.fromInt plan.version ++ ").")
                                )
                      }
                    , fetchRf
                    )

                Err err ->
                    ( { m | feedback = Just (Feedback FeedbackErr (formatApiError "RF re-plan" err)) }
                    , Cmd.none
                    )

        -- Upgrades
        RefreshUpgrades ->
            ( { model
                | inFlight = model.inFlight + 1
                , upgrades =
                    case model.upgrades of
                        Loaded u ->
                            Loaded u

                        _ ->
                            Loading
              }
            , fetchUpgrades GotUpgrades
            )

        PollUpgrades _ ->
            if hasActiveUpgrade model.upgrades then
                ( model, fetchUpgrades GotUpgradesPoll )

            else
                ( model, Cmd.none )

        UpdateUpgradeRelease v ->
            ( updateUpgradeForm (\f -> { f | targetRelease = v }) model, Cmd.none )

        UpdateUpgradeAsuUrl v ->
            ( updateUpgradeForm (\f -> { f | asuUrl = v }) model, Cmd.none )

        UpdateUpgradePackages v ->
            ( updateUpgradeForm (\f -> { f | packages = v }) model, Cmd.none )

        SubmitStartUpgrade ->
            let
                rel =
                    String.trim model.upgradeForm.targetRelease
            in
            if String.isEmpty rel then
                ( { model | feedback = Just (Feedback FeedbackErr "Target release is required.") }
                , Cmd.none
                )

            else
                ( { model
                    | inFlight = model.inFlight + 1
                    , feedback = Just (Feedback FeedbackInfo ("Starting rolling upgrade to " ++ rel ++ "…"))
                  }
                , submitStartUpgrade model.upgradeForm
                )

        GotStartUpgradeResult result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok run ->
                    ( { m
                        | upgradeForm = initialUpgradeForm
                        , inFlight = m.inFlight + 1
                        , feedback =
                            Just
                                (Feedback FeedbackOk
                                    ("Started upgrade " ++ run.runId ++ " for " ++ run.targetRelease ++ ".")
                                )
                      }
                    , fetchUpgrades GotUpgrades
                    )

                Err err ->
                    ( { m | feedback = Just (Feedback FeedbackErr (formatApiError "Start upgrade" err)) }
                    , Cmd.none
                    )

        AbortUpgrade runId ->
            ( { model
                | inFlight = model.inFlight + 1
                , feedback = Just (Feedback FeedbackInfo ("Aborting upgrade " ++ runId ++ "…"))
              }
            , submitAbortUpgrade runId
            )

        GotAbortUpgradeResult runId result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok aborted ->
                    let
                        msgText =
                            if aborted then
                                "Aborted upgrade " ++ runId ++ "."

                            else
                                "Upgrade " ++ runId ++ " was already finished."
                    in
                    ( { m
                        | inFlight = m.inFlight + 1
                        , feedback = Just (Feedback FeedbackOk msgText)
                      }
                    , fetchUpgrades GotUpgrades
                    )

                Err err ->
                    ( { m | feedback = Just (Feedback FeedbackErr (formatApiError "Abort upgrade" err)) }
                    , Cmd.none
                    )

        -- Health & Alerts
        RefreshHealth ->
            ( { model
                | inFlight = model.inFlight + 2
                , alerts =
                    case model.alerts of
                        Loaded a ->
                            Loaded a

                        _ ->
                            Loading
                , telemetry =
                    case model.telemetry of
                        Loaded t ->
                            Loaded t

                        _ ->
                            Loading
              }
            , Cmd.batch
                [ fetchAlerts model.showAckedAlerts
                , fetchTelemetry False
                ]
            )

        ToggleShowAckedAlerts ->
            let
                nextShow =
                    not model.showAckedAlerts
            in
            ( { model
                | showAckedAlerts = nextShow
                , inFlight = model.inFlight + 1
              }
            , fetchAlerts nextShow
            )

        AckAlert alertId ->
            ( { model | inFlight = model.inFlight + 1 }
            , submitAckAlert (Just alertId) False
            )

        AckAllAlerts ->
            ( { model
                | inFlight = model.inFlight + 1
                , feedback = Just (Feedback FeedbackInfo "Acknowledging all alerts…")
              }
            , submitAckAlert Nothing True
            )

        GotAckAlertsResult result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok count ->
                    ( { m
                        | inFlight = m.inFlight + 1
                        , feedback =
                            Just
                                (Feedback FeedbackOk
                                    ("Acknowledged " ++ String.fromInt count ++ " alert" ++ plural count ++ ".")
                                )
                      }
                    , fetchAlerts m.showAckedAlerts
                    )

                Err err ->
                    ( { m | feedback = Just (Feedback FeedbackErr (formatApiError "Acknowledge alert" err)) }
                    , Cmd.none
                    )

        CollectTelemetry ->
            ( { model
                | inFlight = model.inFlight + 2
                , feedback = Just (Feedback FeedbackInfo "Collecting live telemetry from WIREs…")
              }
            , Cmd.batch
                [ fetchTelemetry True
                , fetchAlerts model.showAckedAlerts
                ]
            )

        -- Cluster
        RefreshCluster ->
            ( { model
                | inFlight = model.inFlight + 1
                , cluster =
                    case model.cluster of
                        Loaded c ->
                            Loaded c

                        _ ->
                            Loading
              }
            , fetchCluster
            )

        StepDownLeader ->
            ( { model
                | inFlight = model.inFlight + 1
                , feedback = Just (Feedback FeedbackInfo "Requesting leader step-down…")
              }
            , submitStepDown
            )

        GotStepDownResult result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok () ->
                    ( { m
                        | inFlight = m.inFlight + 1
                        , feedback = Just (Feedback FeedbackOk "Leader step-down initiated.")
                      }
                    , fetchCluster
                    )

                Err err ->
                    ( { m | feedback = Just (Feedback FeedbackErr (formatApiError "Step down" err)) }
                    , Cmd.none
                    )

        AskRemoveMember nodeId maybeHeadId ->
            ( { model
                | confirmRemoveMember =
                    Just
                        { nodeId = nodeId
                        , headId = Maybe.withDefault "" maybeHeadId
                        }
              }
            , Cmd.none
            )

        UpdateRemoveHeadId v ->
            ( { model | confirmRemoveMember = Maybe.map (\c -> { c | headId = v }) model.confirmRemoveMember }
            , Cmd.none
            )

        CancelRemoveMember ->
            ( { model | confirmRemoveMember = Nothing }, Cmd.none )

        ConfirmRemoveMember ->
            case model.confirmRemoveMember of
                Nothing ->
                    ( model, Cmd.none )

                Just conf ->
                    let
                        hid =
                            String.trim conf.headId
                    in
                    if String.isEmpty hid then
                        ( { model | feedback = Just (Feedback FeedbackErr "HEAD ID (hex) is required to remove a cluster member.") }
                        , Cmd.none
                        )

                    else
                        ( { model
                            | confirmRemoveMember = Nothing
                            , inFlight = model.inFlight + 1
                            , feedback =
                                Just
                                    (Feedback FeedbackInfo
                                        ("Removing cluster member " ++ String.fromInt conf.nodeId ++ "…")
                                    )
                          }
                        , submitRemoveMember conf.nodeId hid
                        )

        GotRemoveMemberResult nodeId result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok st ->
                    ( { m
                        | cluster = Loaded st
                        , feedback =
                            Just
                                (Feedback FeedbackOk
                                    ("Removed cluster member " ++ String.fromInt nodeId ++ ".")
                                )
                      }
                    , Cmd.none
                    )

                Err err ->
                    ( { m | feedback = Just (Feedback FeedbackErr (formatApiError "Remove member" err)) }
                    , Cmd.none
                    )

        UpdateAddNodeId v ->
            ( updateAddMember (\f -> { f | nodeId = v }) model, Cmd.none )

        UpdateAddPubkey v ->
            ( updateAddMember (\f -> { f | pubkey = v }) model, Cmd.none )

        UpdateAddMgmtEndpoint v ->
            ( updateAddMember (\f -> { f | mgmtEndpoint = v }) model, Cmd.none )

        UpdateAddRaftAddr v ->
            ( updateAddMember (\f -> { f | raftAddr = v }) model, Cmd.none )

        UpdateAddHttpAddr v ->
            ( updateAddMember (\f -> { f | httpAddr = v }) model, Cmd.none )

        SubmitAddMember ->
            case String.toInt (String.trim model.addMemberForm.nodeId) of
                Nothing ->
                    ( { model | feedback = Just (Feedback FeedbackErr "Node ID must be a positive integer.") }
                    , Cmd.none
                    )

                Just nid ->
                    if nid <= 0 then
                        ( { model | feedback = Just (Feedback FeedbackErr "Node ID must be a positive integer.") }
                        , Cmd.none
                        )

                    else
                        ( { model
                            | inFlight = model.inFlight + 1
                            , feedback = Just (Feedback FeedbackInfo ("Adding cluster member " ++ String.fromInt nid ++ "…"))
                          }
                        , submitAddMember nid model.addMemberForm
                        )

        GotAddMemberResult result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok st ->
                    ( { m
                        | cluster = Loaded st
                        , addMemberForm = initialAddMemberForm
                        , feedback = Just (Feedback FeedbackOk "Added cluster member.")
                      }
                    , Cmd.none
                    )

                Err err ->
                    ( { m | feedback = Just (Feedback FeedbackErr (formatApiError "Add member" err)) }
                    , Cmd.none
                    )

        UpdatePromoteVoterIds v ->
            ( { model | promoteVoterIds = v }, Cmd.none )

        SubmitPromoteVoters ->
            let
                parsed =
                    parseIntList model.promoteVoterIds
            in
            case parsed of
                Err errMsg ->
                    ( { model | feedback = Just (Feedback FeedbackErr errMsg) }, Cmd.none )

                Ok ids ->
                    if List.isEmpty ids then
                        ( { model | feedback = Just (Feedback FeedbackErr "Enter at least one voter node ID.") }
                        , Cmd.none
                        )

                    else
                        ( { model
                            | inFlight = model.inFlight + 1
                            , feedback = Just (Feedback FeedbackInfo "Promoting cluster voters…")
                          }
                        , submitPromoteVoters ids
                        )

        GotPromoteVotersResult result ->
            let
                m =
                    decInFlight model
            in
            case result of
                Ok st ->
                    ( { m
                        | cluster = Loaded st
                        , promoteVoterIds = ""
                        , feedback = Just (Feedback FeedbackOk "Updated cluster voters.")
                      }
                    , Cmd.none
                    )

                Err err ->
                    ( { m | feedback = Just (Feedback FeedbackErr (formatApiError "Promote voters" err)) }
                    , Cmd.none
                    )


loadTabData : Tab -> Model -> ( Model, Cmd Msg )
loadTabData tab model =
    case model.status of
        Loaded snap ->
            if snap.generation == Nothing then
                ( model, Cmd.none )

            else
                case tab of
                    OverviewTab ->
                        ( { model
                            | inFlight = model.inFlight + 4
                            , fabric = keepLoadedOrLoading model.fabric
                            , networks = keepLoadedOrLoading model.networks
                            , intentHistory = keepLoadedOrLoading model.intentHistory
                          }
                        , Cmd.batch [ fetchStatus SyncNone, fetchFabric, fetchNetworks, fetchIntentHistory ]
                        )

                    WifiTab ->
                        ( { model
                            | inFlight = model.inFlight + 1
                            , networks = keepLoadedOrLoading model.networks
                          }
                        , fetchNetworks
                        )

                    FabricTab ->
                        ( { model
                            | inFlight = model.inFlight + 2
                            , fabric = keepLoadedOrLoading model.fabric
                            , backhaul = keepLoadedOrLoading model.backhaul
                          }
                        , Cmd.batch [ fetchFabric, fetchBackhaul ]
                        )

                    RfTab ->
                        ( { model
                            | inFlight = model.inFlight + 1
                            , rf = keepLoadedOrLoading model.rf
                          }
                        , fetchRf
                        )

                    UpgradesTab ->
                        ( { model
                            | inFlight = model.inFlight + 1
                            , upgrades = keepLoadedOrLoading model.upgrades
                          }
                        , fetchUpgrades GotUpgrades
                        )

                    HealthTab ->
                        ( { model
                            | inFlight = model.inFlight + 2
                            , alerts = keepLoadedOrLoading model.alerts
                            , telemetry = keepLoadedOrLoading model.telemetry
                          }
                        , Cmd.batch [ fetchAlerts model.showAckedAlerts, fetchTelemetry False ]
                        )

                    ClusterTab ->
                        ( { model
                            | inFlight = model.inFlight + 1
                            , cluster = keepLoadedOrLoading model.cluster
                          }
                        , fetchCluster
                        )

        _ ->
            ( model, Cmd.none )


keepLoadedOrLoading : LoadState a -> LoadState a
keepLoadedOrLoading st =
    case st of
        Loaded x ->
            Loaded x

        _ ->
            Loading


decInFlight : Model -> Model
decInFlight model =
    { model | inFlight = max 0 (model.inFlight - 1) }


updateSetup : (SetupForm -> SetupForm) -> Model -> Model
updateSetup fn model =
    { model | setupForm = fn model.setupForm }


updateJoin : (JoinForm -> JoinForm) -> Model -> Model
updateJoin fn model =
    { model | joinForm = fn model.joinForm }


updateTs : (TailscaleForm -> TailscaleForm) -> Model -> Model
updateTs fn model =
    { model | tsForm = fn model.tsForm }


updateCell : (CellularForm -> CellularForm) -> Model -> Model
updateCell fn model =
    { model | cellForm = fn model.cellForm }


updateUpgradeForm : (UpgradeForm -> UpgradeForm) -> Model -> Model
updateUpgradeForm fn model =
    { model | upgradeForm = fn model.upgradeForm }


updateAddMember : (AddMemberForm -> AddMemberForm) -> Model -> Model
updateAddMember fn model =
    { model | addMemberForm = fn model.addMemberForm }


updateNetworkForm : (NetworkForm -> NetworkForm) -> Model -> Model
updateNetworkForm fn model =
    { model | networkForm = Maybe.map fn model.networkForm }


syncForms : SyncMode -> StatusSnapshot -> Model -> Model
syncForms syncMode snap model =
    let
        wires =
            allWires snap

        selectedWire =
            if not (String.isEmpty model.selectedWire) && List.any (\w -> w.wireId == model.selectedWire) wires then
                model.selectedWire

            else
                case List.head snap.connectedWires of
                    Just wid ->
                        wid

                    Nothing ->
                        wires |> List.head |> Maybe.map .wireId |> Maybe.withDefault ""

        site =
            activeSite snap

        targetWire =
            findWire selectedWire wires

        nextTs =
            case syncMode of
                SyncAll ->
                    hydrateTailscaleForm site

                SyncTailscale ->
                    hydrateTailscaleForm site

                _ ->
                    model.tsForm

        nextCell =
            case syncMode of
                SyncAll ->
                    hydrateCellularForm targetWire

                SyncCellular ->
                    hydrateCellularForm targetWire

                _ ->
                    model.cellForm
    in
    { model
        | selectedWire = selectedWire
        , tsForm = nextTs
        , cellForm = nextCell
    }


hydrateTailscaleForm : Maybe SiteStatus -> TailscaleForm
hydrateTailscaleForm maybeSite =
    case maybeSite |> Maybe.andThen .tailscaleConfig of
        Nothing ->
            initialTailscaleForm

        Just cfg ->
            { enabled = cfg.enabled
            , authKey = ""
            , domain = Maybe.withDefault "" cfg.tailnetDomain
            , exitNode = cfg.advertiseExitNode
            , acceptRoutes = cfg.acceptRoutes
            , ssh = cfg.ssh
            , clearKey = False
            }


hydrateCellularForm : Maybe WireStatus -> CellularForm
hydrateCellularForm maybeWire =
    case maybeWire |> Maybe.andThen .cellular of
        Nothing ->
            initialCellularForm

        Just cell ->
            { enabled = True
            , device = cell.device
            , apn = Maybe.withDefault "" cell.apn
            , mtu = cell.mtu |> Maybe.map String.fromInt |> Maybe.withDefault ""
            , metric = cell.metric |> Maybe.map String.fromInt |> Maybe.withDefault ""
            }



-- SUBSCRIPTIONS


subscriptions : Model -> Sub Msg
subscriptions model =
    if hasActiveUpgrade model.upgrades then
        Time.every upgradePollIntervalMs PollUpgrades

    else
        Sub.none


hasActiveUpgrade : LoadState (List UpgradeRun) -> Bool
hasActiveUpgrade state =
    case state of
        Loaded runs ->
            List.any isRunActive runs

        _ ->
            False


isRunActive : UpgradeRun -> Bool
isRunActive run =
    not (List.member (String.toLower run.state) [ "completed", "succeeded", "failed", "aborted", "rolled_back" ])



-- VIEW


view : Model -> Html Msg
view model =
    div [ class "page" ]
        [ viewHeader model
        , if model.inFlight > 0 then
            div [ class "loading-line" ] []

          else
            text ""
        , viewFeedback model.feedback
        , viewBody model
        ]


viewHeader : Model -> Html Msg
viewHeader model =
    let
        pendingCount =
            pendingWireCount model.fabric

        clusterRoleLabel =
            clusterRoleText model.cluster

        clusterRoleClass =
            case clusterRoleLabel of
                "leader" ->
                    "badge badge-btn badge-ok"

                "follower" ->
                    "badge badge-btn badge-accent"

                _ ->
                    "badge badge-btn"
    in
    header [ class "header" ]
        [ h1 [ class "wordmark" ] [ text "headwires" ]
        , case model.status of
            Loading ->
                div [ class "header-right" ]
                    [ span [ class "header-meta mono" ] [ text "connecting…" ] ]

            NotAsked ->
                div [ class "header-right" ]
                    [ span [ class "header-meta mono" ] [ text "connecting…" ] ]

            Failed _ ->
                div [ class "header-right" ]
                    [ span [ class "header-meta mono" ] [ text "unreachable" ]
                    , button [ type_ "button", class "text-link", onClick RetryStatus ] [ text "Retry" ]
                    ]

            Loaded snap ->
                let
                    connCount =
                        List.length snap.connectedWires

                    connText =
                        if connCount == 0 then
                            "no wire"

                        else
                            String.fromInt connCount ++ " wire" ++ plural connCount

                    genText =
                        case snap.generation of
                            Just g ->
                                "gen " ++ String.fromInt g

                            Nothing ->
                                "setup required"
                in
                div [ class "header-right" ]
                    [ span [ class "header-meta mono" ] [ text (connText ++ " · " ++ genText) ]
                    , if snap.generation /= Nothing && pendingCount > 0 then
                        button
                            [ type_ "button"
                            , class "badge badge-btn badge-warn"
                            , onClick
                                (SelectTab
                                    (if model.expertMode then
                                        FabricTab

                                     else
                                        OverviewTab
                                    )
                                )
                            ]
                            [ text (String.fromInt pendingCount ++ " pending") ]

                      else
                        text ""
                    , if snap.generation /= Nothing && model.activeAlertCount > 0 then
                        button
                            [ type_ "button"
                            , class "badge badge-btn badge-err"
                            , onClick OpenAlertsBadge
                            ]
                            [ text (String.fromInt model.activeAlertCount ++ " alert" ++ plural model.activeAlertCount) ]

                      else
                        text ""
                    , if snap.generation /= Nothing && model.expertMode then
                        button
                            [ type_ "button"
                            , class clusterRoleClass
                            , onClick (SelectTab ClusterTab)
                            ]
                            [ text clusterRoleLabel ]

                      else
                        text ""
                    , if snap.generation /= Nothing then
                        button
                            [ type_ "button"
                            , classList [ ( "expert-toggle", True ), ( "is-active", model.expertMode ) ]
                            , attribute "aria-pressed"
                                (if model.expertMode then
                                    "true"

                                 else
                                    "false"
                                )
                            , onClick ToggleExpertMode
                            ]
                            [ text
                                (if model.expertMode then
                                    "[x] Expert"

                                 else
                                    "[ ] Expert"
                                )
                            ]

                      else
                        text ""
                    ]
        ]


viewFeedback : Maybe Feedback -> Html Msg
viewFeedback maybeFb =
    case maybeFb of
        Nothing ->
            text ""

        Just fb ->
            let
                kindClass =
                    case fb.kind of
                        FeedbackOk ->
                            "feedback-bar ok"

                        FeedbackErr ->
                            "feedback-bar err"

                        FeedbackInfo ->
                            "feedback-bar info"
            in
            div [ class kindClass, attribute "role" "status", attribute "aria-live" "polite" ]
                [ span [ class "feedback-text" ] [ text fb.message ]
                , div [ class "feedback-actions" ]
                    [ button
                        [ type_ "button"
                        , class "dismiss-btn"
                        , attribute "aria-label" "Dismiss message"
                        , onClick DismissFeedback
                        ]
                        [ text "×" ]
                    ]
                ]


viewBody : Model -> Html Msg
viewBody model =
    case model.status of
        Loaded snap ->
            case snap.generation of
                Nothing ->
                    viewSetupView snap model

                Just gen ->
                    div []
                        [ viewTabBar model
                        , main_ []
                            [ if not model.expertMode && isExpertOnlyTab model.activeTab then
                                viewOverviewTab gen snap model

                              else
                                case model.activeTab of
                                    OverviewTab ->
                                        viewOverviewTab gen snap model

                                    WifiTab ->
                                        viewWifiTab model

                                    FabricTab ->
                                        viewFabricTab model

                                    RfTab ->
                                        viewRfTab model

                                    UpgradesTab ->
                                        viewUpgradesTab model

                                    HealthTab ->
                                        viewHealthTab model

                                    ClusterTab ->
                                        viewClusterTab model
                            ]
                        ]

        Failed err ->
            section [ class "section" ]
                [ div [ class "section-head" ]
                    [ h2 [ class "section-title" ] [ text "Controller Unreachable" ]
                    , button [ type_ "button", class "text-link", onClick RetryStatus ] [ text "Retry" ]
                    ]
                , div [ class "empty-line" ] [ text err ]
                ]

        _ ->
            section [ class "section" ]
                [ div [ class "empty-line" ] [ text "Connecting to HEAD controller…" ] ]


viewTabBar : Model -> Html Msg
viewTabBar model =
    let
        pendingCount =
            pendingWireCount model.fabric

        tabBtn tab labelText maybeCount =
            button
                [ type_ "button"
                , classList [ ( "tab", True ), ( "active", model.activeTab == tab ) ]
                , attribute "role" "tab"
                , attribute "aria-selected"
                    (if model.activeTab == tab then
                        "true"

                     else
                        "false"
                    )
                , onClick (SelectTab tab)
                ]
                [ text labelText
                , case maybeCount of
                    Just ( n, isErr ) ->
                        if n > 0 then
                            span [ classList [ ( "tab-count", True ), ( "err", isErr ) ] ]
                                [ text ("(" ++ String.fromInt n ++ ")") ]

                        else
                            text ""

                    Nothing ->
                        text ""
                ]
    in
    nav [ class "tabs", attribute "role" "tablist", attribute "aria-label" "HEAD sections" ]
        (if model.expertMode then
            [ tabBtn OverviewTab "Overview" Nothing
            , tabBtn WifiTab "Wi-Fi" Nothing
            , tabBtn FabricTab "Fabric & Backhaul" (Just ( pendingCount, False ))
            , tabBtn RfTab "RF & Roaming" Nothing
            , tabBtn UpgradesTab "Upgrades" Nothing
            , tabBtn HealthTab "Health & Alerts" (Just ( model.activeAlertCount, True ))
            , tabBtn ClusterTab "Cluster" Nothing
            ]

         else
            [ tabBtn OverviewTab "Overview" (Just ( pendingCount, False ))
            , tabBtn WifiTab "Wi-Fi" Nothing
            ]
        )



-- SETUP VIEW


viewSetupView : StatusSnapshot -> Model -> Html Msg
viewSetupView snap model =
    let
        sf =
            model.setupForm

        hintText =
            case snap.connectedWires of
                [] ->
                    "Waiting for local router agent to connect…"

                first :: _ ->
                    "Connected: " ++ first

        isBusy =
            model.inFlight > 0
    in
    main_ []
        [ section [ class "section", attribute "aria-label" "Initial setup" ]
            [ div [ class "section-head" ]
                [ h2 [ class "section-title" ] [ text "Initial Setup" ] ]
            , form [ class "form-grid", onSubmit SubmitSetup, attribute "autocomplete" "off" ]
                [ detailInput "setup-router-name" "Router Name" sf.routerName "router" UpdateSetupRouterName False Nothing (Just 32) "text"
                , detailInput "setup-site-name" "Site Name" sf.siteName "travel" UpdateSetupSiteName False Nothing (Just 32) "text"
                , detailInputMono "setup-country" "Country" sf.country "US" UpdateSetupCountry False Nothing (Just 2) "text"
                , detailInputMono "setup-lan-cidr" "LAN CIDR" sf.lanCidr "Optional — derived 10.x.y.0/24 (default VLAN 1)" UpdateSetupLanCidr False Nothing Nothing "text"
                , detailInputMono "setup-wan-port" "WAN Port" sf.wanPort "Auto-detect (e.g. eth0)" UpdateSetupWanPort False Nothing (Just 16) "text"
                , detailInput "setup-ap-ssid" "Wi-Fi SSID" sf.apSsid "Local network name" UpdateSetupApSsid True Nothing (Just 32) "text"
                , detailInputMono "setup-ap-pass" "Passphrase" sf.apPassphrase "8–63 characters" UpdateSetupApPassphrase True (Just 8) (Just 63) "password"
                , detailSelect "setup-ap-sec"
                    "Security"
                    sf.apSecurity
                    UpdateSetupApSecurity
                    [ ( "sae-mixed", "sae-mixed" )
                    , ( "psk2", "psk2" )
                    , ( "sae", "sae" )
                    ]
                , detailInputMono "setup-cell-dev" "Cellular Path" sf.cellularDevice "Optional (/sys/devices/...)" UpdateSetupCellDevice False Nothing Nothing "text"
                , detailInputMono "setup-cell-apn" "Cellular APN" sf.cellularApn "Optional (e.g. internet)" UpdateSetupCellApn False Nothing Nothing "text"
                , div [ class "detail-row" ]
                    [ span [ class "detail-key" ] [ text "Tailscale" ]
                    , div [ class "option-group" ]
                        [ viewToggle sf.tsEnabled "Enable Tailscale" ToggleSetupTsEnabled False ]
                    ]
                , if sf.tsEnabled then
                    div []
                        [ detailInputMono "setup-ts-key" "Auth Key" sf.tsAuthKey "Optional (tskey-auth-...)" UpdateSetupTsKey False Nothing Nothing "password"
                        , detailInputMono "setup-ts-domain" "Tailnet Domain" sf.tsDomain "Optional (example.ts.net)" UpdateSetupTsDomain False Nothing Nothing "text"
                        , div [ class "detail-row" ]
                            [ span [ class "detail-key" ] [ text "Mesh Options" ]
                            , div [ class "option-group" ]
                                [ viewToggle sf.tsExitNode "Advertise exit node" ToggleSetupTsExit False
                                , viewToggle sf.tsAcceptRoutes "Accept routes" ToggleSetupTsRoutes False
                                , viewToggle sf.tsSsh "Tailscale SSH" ToggleSetupTsSsh False
                                ]
                            ]
                        ]

                  else
                    text ""
                , div [ class "form-actions" ]
                    [ span [ class "row-sub mono" ] [ text hintText ]
                    , button [ type_ "submit", class "action-btn", disabled isBusy ] [ text "Initialize Router" ]
                    ]
                ]
            ]
        ]



-- TAB 1: OVERVIEW


viewOverviewTab : Int -> StatusSnapshot -> Model -> Html Msg
viewOverviewTab gen snap model =
    let
        wires =
            allWires snap

        site =
            activeSite snap

        targetWire =
            findWire model.selectedWire wires
    in
    div []
        ([ viewPendingDevicesSection model
         , viewActiveDevicesSection wires model
         , viewSiteSummarySection gen snap site wires targetWire model
         ]
            ++ (if model.expertMode then
                    [ viewIntentHistorySection gen model
                    , viewUpstreamWifiSection targetWire model
                    , viewTailscaleSection site model
                    , viewCellularSection model
                    ]

                else
                    []
               )
        )


viewPendingDevicesSection : Model -> Html Msg
viewPendingDevicesSection model =
    let
        isBusy =
            model.inFlight > 0
    in
    section [ class "section", attribute "aria-label" "Pending devices" ]
        [ div [ class "section-head" ]
            [ h2 [ class "section-title" ] [ text "Pending Devices" ]
            , button [ type_ "button", class "text-link", onClick RefreshOverview, disabled isBusy ]
                [ text "Refresh" ]
            ]
        , case model.fabric of
            NotAsked ->
                div [ class "empty-line" ] [ text "Loading pending devices…" ]

            Loading ->
                div [ class "empty-line" ] [ text "Loading pending devices…" ]

            Failed err ->
                div [ class "empty-line" ] [ text err ]

            Loaded fab ->
                if List.isEmpty fab.pending then
                    div [ class "empty-line" ] [ text "No devices waiting for approval." ]

                else
                    div [ class "table-wrap" ]
                        [ table [ class "data-table" ]
                            [ thead []
                                [ tr []
                                    [ th [] [ text "WIRE" ]
                                    , th [] [ text "Fingerprint" ]
                                    , th [] [ text "Port" ]
                                    , th [] [ text "Reported By" ]
                                    , th [] [ text "" ]
                                    ]
                                ]
                            , tbody []
                                (List.map
                                    (\p ->
                                        tr []
                                            [ td [ class "mono" ]
                                                [ text p.wireId
                                                , div [ class "cell-note" ] [ text (shortTimestamp p.lastSeen) ]
                                                ]
                                            , td [ class "mono muted", title p.fingerprint ]
                                                [ text (truncateStr 18 p.fingerprint) ]
                                            , td [ class "mono" ] [ text (nonEmptyOrDash p.observedPort) ]
                                            , td [ class "mono muted" ] [ text (nonEmptyOrDash p.reportedBy) ]
                                            , td [ class "actions-cell" ]
                                                [ button
                                                    [ type_ "button"
                                                    , class "action-btn"
                                                    , disabled isBusy
                                                    , onClick (ApproveWire p.wireId)
                                                    ]
                                                    [ text "Approve" ]
                                                ]
                                            ]
                                    )
                                    fab.pending
                                )
                            ]
                        ]
        ]


viewActiveDevicesSection : List WireStatus -> Model -> Html Msg
viewActiveDevicesSection wires model =
    let
        fabricWires =
            case model.fabric of
                Loaded fab ->
                    fab.wires

                _ ->
                    Dict.empty
    in
    section [ class "section", attribute "aria-label" "Active devices" ]
        [ div [ class "section-head" ]
            [ h2 [ class "section-title" ] [ text "Active Devices" ] ]
        , if List.isEmpty wires then
            div [ class "empty-line" ] [ text "No active devices yet." ]

          else
            div []
                (List.map
                    (\w ->
                        let
                            live =
                                Dict.get w.wireId fabricWires

                            uplinkText =
                                deviceUplinkSummary live

                            metaParts =
                                List.filterMap identity
                                    [ w.board
                                    , w.wanPort |> Maybe.map (\p -> "WAN: " ++ p)
                                    ]
                        in
                        div [ class "row" ]
                            [ div [ class "row-main" ]
                                [ div [ class "row-title" ]
                                    [ strong [ class "mono" ] [ text (wireDisplayName w.name w.wireId) ]
                                    , if not (String.isEmpty w.name) && w.name /= w.wireId then
                                        span [ class "row-sub mono", style "margin-left" "0.5rem" ] [ text w.wireId ]

                                      else
                                        text ""
                                    ]
                                , if List.isEmpty metaParts then
                                    text ""

                                  else
                                    div [ class "row-sub mono" ] [ text (String.join " · " metaParts) ]
                                ]
                            , div [ class "row-meta mono" ]
                                [ if uplinkText == "—" then
                                    text ""

                                  else
                                    span [] [ text uplinkText ]
                                , if w.connected then
                                    span [ class "pill pill-ok" ] [ text "online" ]

                                  else
                                    span [ class "pill pill-info" ] [ text "offline" ]
                                ]
                            ]
                    )
                    wires
                )
        ]


viewSiteSummarySection : Int -> StatusSnapshot -> Maybe SiteStatus -> List WireStatus -> Maybe WireStatus -> Model -> Html Msg
viewSiteSummarySection gen snap maybeSite wires maybeWire model =
    let
        siteDisplay =
            case maybeSite of
                Just s ->
                    if String.isEmpty s.name then
                        s.siteId

                    else if model.expertMode then
                        s.name ++ " (" ++ s.siteId ++ ")"

                    else
                        s.name

                Nothing ->
                    snap.siteId

        boardText =
            maybeWire |> Maybe.andThen .board |> Maybe.withDefault "—"

        summaryParts =
            List.filterMap identity
                [ maybeWire |> Maybe.andThen .wanPort |> Maybe.map (\w -> "wan " ++ w)
                , maybeSite |> Maybe.andThen .lanCidr |> Maybe.map (\l -> "lan " ++ l)
                , maybeSite |> Maybe.andThen .apSsid |> Maybe.map (\a -> "ap " ++ a)
                ]

        summaryText =
            if List.isEmpty summaryParts then
                "—"

            else
                String.join " · " summaryParts

        showSelector =
            List.length wires > 1 || List.length snap.connectedWires > 1
    in
    section [ class "section", attribute "aria-label" "Site summary" ]
        [ div [ class "section-head" ]
            [ h2 [ class "section-title" ] [ text "Site Summary" ]
            , div [ class "head-actions" ]
                [ if showSelector then
                    div [ class "wire-select-wrap" ]
                        [ label [ for "wire-select", class "detail-key" ] [ text "Router" ]
                        , select
                            [ id "wire-select"
                            , class "wire-select mono"
                            , value model.selectedWire
                            , onInput SelectWire
                            ]
                            (List.map
                                (\w ->
                                    let
                                        baseName =
                                            if String.isEmpty w.name then
                                                w.wireId

                                            else
                                                w.name ++ " (" ++ w.wireId ++ ")"

                                        suffix =
                                            if w.connected then
                                                ""

                                            else
                                                " [offline]"
                                    in
                                    option [ value w.wireId, selected (w.wireId == model.selectedWire) ]
                                        [ text (baseName ++ suffix) ]
                                )
                                wires
                            )
                        ]

                  else
                    text ""
                , button [ type_ "button", class "text-link", onClick RefreshOverview, disabled (model.inFlight > 0) ]
                    [ text "Refresh" ]
                ]
            ]
        , detailStatic "Site" siteDisplay "mono"
        , detailStatic "Generation" ("gen " ++ String.fromInt gen) "mono"
        , if model.expertMode then
            div []
                [ detailStatic "Board"
                    boardText
                    (if boardText == "—" then
                        "mono muted"

                     else
                        "mono"
                    )
                , detailStatic "Config"
                    summaryText
                    (if summaryText == "—" then
                        "mono muted"

                     else
                        "mono"
                    )
                ]

          else
            text ""
        , viewSummaryStrip snap model
        ]


viewSummaryStrip : StatusSnapshot -> Model -> Html Msg
viewSummaryStrip snap model =
    let
        wires =
            allWires snap

        connCount =
            List.length snap.connectedWires

        pendingCount =
            pendingWireCount model.fabric

        wifiCountText =
            case model.networks of
                Loaded ns ->
                    String.fromInt (List.length ns.networks)

                Failed _ ->
                    "—"

                _ ->
                    "…"

        ( votersValue, votersSub, votersClass ) =
            case model.cluster of
                Loaded c ->
                    if c.clustered then
                        ( String.fromInt (List.length c.voters) ++ "/" ++ String.fromInt c.autoHa.targetVoters
                        , c.role
                        , if c.isLeader then
                            "summary-value ok"

                          else
                            "summary-value accent"
                        )

                    else
                        ( "standalone", "single-node", "summary-value" )

                Failed _ ->
                    ( "—", "unavailable", "summary-value" )

                _ ->
                    ( "…", "loading", "summary-value" )

        activeCell =
            button
                [ type_ "button"
                , class "summary-cell"
                , onClick
                    (SelectTab
                        (if model.expertMode then
                            FabricTab

                         else
                            OverviewTab
                        )
                    )
                ]
                [ span [ class "summary-label" ] [ text "Active Devices" ]
                , span [ class "summary-value" ]
                    [ text (String.fromInt connCount ++ "/" ++ String.fromInt (List.length wires)) ]
                , span [ class "summary-sub" ] [ text "online" ]
                ]

        pendingCell =
            button
                [ type_ "button"
                , class "summary-cell"
                , onClick
                    (SelectTab
                        (if model.expertMode then
                            FabricTab

                         else
                            OverviewTab
                        )
                    )
                ]
                [ span [ class "summary-label" ] [ text "Pending Devices" ]
                , span
                    [ class
                        (if pendingCount > 0 then
                            "summary-value warn"

                         else
                            "summary-value"
                        )
                    ]
                    [ text (String.fromInt pendingCount) ]
                , span [ class "summary-sub" ] [ text "awaiting approval" ]
                ]

        wifiCell =
            button [ type_ "button", class "summary-cell", onClick (SelectTab WifiTab) ]
                [ span [ class "summary-label" ] [ text "Wi-Fi Networks" ]
                , span [ class "summary-value" ] [ text wifiCountText ]
                , span [ class "summary-sub" ] [ text "configured" ]
                ]

        alertsCell =
            button [ type_ "button", class "summary-cell", onClick (SelectTab HealthTab) ]
                [ span [ class "summary-label" ] [ text "Alerts" ]
                , span
                    [ class
                        (if model.activeAlertCount > 0 then
                            "summary-value err"

                         else
                            "summary-value ok"
                        )
                    ]
                    [ text (String.fromInt model.activeAlertCount) ]
                , span [ class "summary-sub" ] [ text "active" ]
                ]

        votersCell =
            button [ type_ "button", class "summary-cell", onClick (SelectTab ClusterTab) ]
                [ span [ class "summary-label" ] [ text "Cluster Voters" ]
                , span [ class votersClass ] [ text votersValue ]
                , span [ class "summary-sub" ] [ text votersSub ]
                ]
    in
    if model.expertMode then
        div [ class "summary-strip summary-strip-5", attribute "aria-label" "Quick summary" ]
            [ activeCell
            , pendingCell
            , wifiCell
            , alertsCell
            , votersCell
            ]

    else
        div [ class "summary-strip summary-strip-3", attribute "aria-label" "Quick summary" ]
            [ activeCell
            , pendingCell
            , wifiCell
            ]


viewIntentHistorySection : Int -> Model -> Html Msg
viewIntentHistorySection currentGen model =
    section [ class "section", attribute "aria-label" "Intent history" ]
        [ div [ class "section-head" ]
            [ h2 [ class "section-title" ] [ text "Intent History & Rollback" ]
            , button [ type_ "button", class "text-link", onClick RefreshIntentHistory, disabled (model.inFlight > 0) ]
                [ text "Refresh" ]
            ]
        , case model.intentHistory of
            NotAsked ->
                div [ class "empty-line" ] [ text "Click Refresh to load intent history." ]

            Loading ->
                div [ class "empty-line" ] [ text "Loading intent history…" ]

            Failed err ->
                div [ class "empty-line" ] [ text err ]

            Loaded gens ->
                if List.isEmpty gens then
                    div [ class "empty-line" ] [ text "No intent generations recorded yet." ]

                else
                    div [ class "table-wrap" ]
                        [ table [ class "data-table" ]
                            [ thead []
                                [ tr []
                                    [ th [] [ text "Gen" ]
                                    , th [] [ text "Created" ]
                                    , th [] [ text "Note" ]
                                    , th [] [ text "" ]
                                    ]
                                ]
                            , tbody []
                                (List.map
                                    (\g ->
                                        let
                                            isCurrent =
                                                g.generation == currentGen

                                            confirming =
                                                model.confirmRollbackGen == Just g.generation
                                        in
                                        tr []
                                            [ td [ class "mono" ]
                                                [ text ("gen " ++ String.fromInt g.generation)
                                                , if isCurrent then
                                                    span [ class "pill pill-ok", style "margin-left" "0.45rem" ] [ text "current" ]

                                                  else
                                                    text ""
                                                ]
                                            , td [ class "mono muted" ] [ text (shortTimestamp g.createdAt) ]
                                            , td []
                                                [ text
                                                    (if String.isEmpty g.note then
                                                        "—"

                                                     else
                                                        g.note
                                                    )
                                                , if String.isEmpty g.author then
                                                    text ""

                                                  else
                                                    div [ class "cell-note mono" ] [ text ("by " ++ g.author) ]
                                                ]
                                            , td [ class "actions-cell" ]
                                                [ if isCurrent then
                                                    text ""

                                                  else if confirming then
                                                    div [ class "confirm-group" ]
                                                        [ span [ class "confirm-label" ] [ text "Confirm rollback?" ]
                                                        , button
                                                            [ type_ "button"
                                                            , class "danger-btn"
                                                            , disabled (model.inFlight > 0)
                                                            , onClick (ConfirmRollback g.generation)
                                                            ]
                                                            [ text "Rollback" ]
                                                        , button
                                                            [ type_ "button"
                                                            , class "text-link"
                                                            , onClick CancelRollback
                                                            ]
                                                            [ text "Cancel" ]
                                                        ]

                                                  else
                                                    button
                                                        [ type_ "button"
                                                        , class "text-link danger"
                                                        , disabled (model.inFlight > 0)
                                                        , onClick (AskRollback g.generation)
                                                        ]
                                                        [ text "Rollback" ]
                                                ]
                                            ]
                                    )
                                    gens
                                )
                            ]
                        ]
        ]


viewUpstreamWifiSection : Maybe WireStatus -> Model -> Html Msg
viewUpstreamWifiSection maybeWire model =
    let
        uplinks =
            maybeWire |> Maybe.map .wifiSta |> Maybe.withDefault []

        targetWireId =
            maybeWire |> Maybe.map .wireId |> Maybe.withDefault model.selectedWire

        jf =
            model.joinForm

        isOpen =
            jf.security == "none"

        isBusy =
            model.inFlight > 0
    in
    section [ class "section", attribute "aria-label" "Upstream Wi-Fi" ]
        [ div [ class "section-head" ]
            [ h2 [ class "section-title" ] [ text "Upstream Wi-Fi" ]
            , button [ type_ "button", class "text-link", onClick ScanWifi, disabled isBusy ]
                [ text "Scan Wi-Fi" ]
            ]
        , if List.isEmpty uplinks then
            div [ class "empty-line" ] [ text "No Wi-Fi STA uplink configured." ]

          else
            div []
                (List.map
                    (\u ->
                        let
                            parts =
                                [ u.name, u.device, u.security ]
                                    ++ (case u.bssid of
                                            Just b ->
                                                [ b ]

                                            Nothing ->
                                                []
                                       )
                                    ++ (if u.untrusted then
                                            [ "untrusted" ]

                                        else
                                            []
                                       )
                        in
                        div [ class "row" ]
                            [ div [ class "row-main" ]
                                [ div [ class "row-title" ] [ text u.ssid ]
                                , div [ class "row-sub mono" ] [ text (String.join " · " parts) ]
                                ]
                            , div [ class "row-meta" ]
                                [ viewToggle
                                    u.captivePortal
                                    "Captive portal mode"
                                    (ToggleCaptivePortal targetWireId u.name (not u.captivePortal))
                                    isBusy
                                ]
                            ]
                    )
                    uplinks
                )
        , h3 [ class "subsection-title" ] [ span [] [ text "Nearby Networks" ] ]
        , case model.scannedNetworks of
            Nothing ->
                div [ class "empty-line" ] [ text "Click Scan Wi-Fi to search nearby networks." ]

            Just [] ->
                div [ class "empty-line" ] [ text "No networks found." ]

            Just nets ->
                div []
                    (List.map
                        (\net ->
                            let
                                selectedNet =
                                    jf.selectedKey == networkKey net
                            in
                            button
                                [ type_ "button"
                                , classList [ ( "row", True ), ( "net-row", True ), ( "selected", selectedNet ) ]
                                , onClick (PickWifiNetwork net)
                                ]
                                [ div [ class "row-main" ]
                                    [ div [ class "row-title" ] [ text net.ssid ]
                                    , div [ class "row-sub mono" ]
                                        [ text (Maybe.withDefault "unknown" net.bssid ++ " · ch " ++ String.fromInt net.channel) ]
                                    ]
                                , div [ class "row-meta mono" ]
                                    [ span [] [ text net.band ]
                                    , span [] [ text net.security ]
                                    , strong [] [ text (String.fromInt net.signalDbm ++ " dBm") ]
                                    ]
                                ]
                        )
                        nets
                    )
        , div [ class "subsection-title" ]
            [ span [] [ text "Join Wi-Fi Network" ]
            , button [ type_ "button", class "text-link", onClick ClearJoinForm ] [ text "Clear" ]
            ]
        , form [ class "form-grid", onSubmit SubmitJoinWifi, attribute "autocomplete" "off" ]
            [ detailInput "join-ssid" "SSID" jf.ssid "Network name" UpdateJoinSsid True Nothing (Just 32) "text"
            , detailSelect "join-band"
                "Band"
                jf.band
                UpdateJoinBand
                [ ( "5g", "5g" ), ( "2g", "2g" ), ( "6g", "6g" ) ]
            , detailSelect "join-sec"
                "Security"
                jf.security
                UpdateJoinSecurity
                [ ( "sae-mixed", "sae-mixed" )
                , ( "psk2", "psk2" )
                , ( "sae", "sae" )
                , ( "none", "none (open)" )
                ]
            , if isOpen then
                text ""

              else
                detailInputMono "join-pass" "Passphrase" jf.passphrase "8–63 characters" UpdateJoinPassphrase True (Just 8) (Just 63) "password"
            , detailInputMono "join-bssid" "BSSID" jf.bssid "Optional (AA:BB:CC:DD:EE:FF)" UpdateJoinBssid False Nothing Nothing "text"
            , div [ class "detail-row" ]
                [ span [ class "detail-key" ] [ text "Options" ]
                , div [ class "option-group" ]
                    [ viewToggle jf.untrusted "Untrusted upstream" ToggleJoinUntrusted False
                    , viewToggle jf.captivePortal "Captive portal mode" ToggleJoinPortal False
                    ]
                ]
            , div [ class "form-actions" ]
                [ span [ class "row-sub" ]
                    [ text
                        (if isOpen then
                            "Open network — enable captive portal mode if a sign-in page is needed."

                         else
                            ""
                        )
                    ]
                , button [ type_ "submit", class "action-btn", disabled isBusy ] [ text "Join & apply" ]
                ]
            ]
        ]


viewTailscaleSection : Maybe SiteStatus -> Model -> Html Msg
viewTailscaleSection maybeSite model =
    let
        cfg =
            maybeSite |> Maybe.andThen .tailscaleConfig

        hasKey =
            cfg |> Maybe.map .hasAuthKey |> Maybe.withDefault False

        tf =
            model.tsForm

        isBusy =
            model.inFlight > 0

        tsView =
            case ( cfg, model.tsLive ) of
                ( Nothing, NotAsked ) ->
                    { stateText = "Disabled", stateClass = "detail-val mono muted", ips = [], authUrl = Nothing }

                ( Nothing, Failed _ ) ->
                    { stateText = "Disabled", stateClass = "detail-val mono muted", ips = [], authUrl = Nothing }

                ( _, NotAsked ) ->
                    { stateText = "Checking…", stateClass = "detail-val mono muted", ips = [], authUrl = Nothing }

                ( _, Loading ) ->
                    { stateText = "Checking…", stateClass = "detail-val mono muted", ips = [], authUrl = Nothing }

                ( _, Failed err ) ->
                    { stateText = err, stateClass = "detail-val mono err", ips = [], authUrl = Nothing }

                ( _, Loaded live ) ->
                    let
                        hostPart =
                            case live.hostname of
                                Just h ->
                                    " · " ++ h

                                Nothing ->
                                    ""

                        cls =
                            if live.backendState == "Running" then
                                "detail-val mono"

                            else
                                "detail-val mono muted"

                        loginLink =
                            if live.backendState == "NeedsLogin" then
                                live.authUrl
                                    |> Maybe.andThen
                                        (\u ->
                                            if isSafeHttpUrl u then
                                                Just u

                                            else
                                                Nothing
                                        )

                            else
                                Nothing
                    in
                    { stateText = live.backendState ++ hostPart, stateClass = cls, ips = live.tailscaleIps, authUrl = loginLink }

        routes =
            cfg |> Maybe.map .advertiseRoutes |> Maybe.withDefault []
    in
    section [ class "section", attribute "aria-label" "Tailscale" ]
        [ div [ class "section-head" ]
            [ h2 [ class "section-title" ] [ text "Tailscale" ]
            , button [ type_ "button", class "text-link", onClick RefreshTailscale, disabled isBusy ]
                [ text "Refresh" ]
            ]
        , div [ class "detail-row" ]
            [ span [ class "detail-key" ] [ text "State" ]
            , span [ class tsView.stateClass ] [ text tsView.stateText ]
            ]
        , if List.isEmpty tsView.ips then
            text ""

          else
            detailStatic "Addresses" (String.join ", " tsView.ips) "mono"
        , case tsView.authUrl of
            Just url ->
                div [ class "detail-row" ]
                    [ span [ class "detail-key" ] [ text "Login" ]
                    , span [ class "detail-val" ]
                        [ a [ class "auth-link", href url, target "_blank", rel "noopener noreferrer" ] [ text url ] ]
                    ]

            Nothing ->
                text ""
        , if List.isEmpty routes then
            text ""

          else
            detailStatic "Routes" (String.join ", " routes) "mono muted"
        , form [ class "form-grid", onSubmit SubmitTailscale, attribute "autocomplete" "off" ]
            [ div [ class "detail-row" ]
                [ span [ class "detail-key" ] [ text "Mesh" ]
                , div [ class "option-group" ]
                    [ viewToggle tf.enabled "Enable Tailscale" ToggleTsEnabled False ]
                ]
            , if tf.enabled then
                div []
                    [ detailInputMono
                        "ts-auth-key"
                        "Auth Key"
                        tf.authKey
                        (if hasKey then
                            "Key saved — leave blank to keep"

                         else
                            "Optional (tskey-auth-...)"
                        )
                        UpdateTsAuthKey
                        False
                        Nothing
                        Nothing
                        "password"
                    , detailInputMono "ts-domain" "Tailnet Domain" tf.domain "Optional (example.ts.net)" UpdateTsDomain False Nothing Nothing "text"
                    , div [ class "detail-row" ]
                        [ span [ class "detail-key" ] [ text "Options" ]
                        , div [ class "option-group" ]
                            [ viewToggle tf.exitNode "Advertise exit node" ToggleTsExit False
                            , viewToggle tf.acceptRoutes "Accept routes" ToggleTsRoutes False
                            , viewToggle tf.ssh "Tailscale SSH" ToggleTsSsh False
                            , if hasKey then
                                viewToggle tf.clearKey "Clear saved key" ToggleTsClearKey False

                              else
                                text ""
                            ]
                        ]
                    ]

              else
                text ""
            , div [ class "form-actions" ]
                [ span [ class "row-sub" ]
                    [ text
                        (if hasKey && tf.enabled && not tf.clearKey then
                            "Auth key is stored and redacted."

                         else
                            ""
                        )
                    ]
                , button [ type_ "submit", class "action-btn", disabled isBusy ] [ text "Apply Tailscale" ]
                ]
            ]
        ]


viewCellularSection : Model -> Html Msg
viewCellularSection model =
    let
        cf =
            model.cellForm

        isBusy =
            model.inFlight > 0
    in
    section [ class "section", attribute "aria-label" "Cellular" ]
        [ div [ class "section-head" ]
            [ h2 [ class "section-title" ] [ text "Cellular / 5G" ] ]
        , form [ class "form-grid", onSubmit SubmitCellular, attribute "autocomplete" "off" ]
            [ div [ class "detail-row" ]
                [ span [ class "detail-key" ] [ text "Uplink" ]
                , div [ class "option-group" ]
                    [ viewToggle cf.enabled "Enable cellular uplink" ToggleCellEnabled False ]
                ]
            , if cf.enabled then
                div []
                    [ detailInputMono "cell-device" "Device Path" cf.device "/sys/devices/..." UpdateCellDevice True Nothing Nothing "text"
                    , detailInputMono "cell-apn" "APN" cf.apn "Optional (e.g. internet)" UpdateCellApn False Nothing Nothing "text"
                    , detailInputMono "cell-mtu" "MTU" cf.mtu "1280" UpdateCellMtu False Nothing Nothing "number"
                    , detailInputMono "cell-metric" "Metric" cf.metric "30" UpdateCellMetric False Nothing Nothing "number"
                    ]

              else
                text ""
            , div [ class "form-actions" ]
                [ span [ class "row-sub" ]
                    [ text
                        (if cf.enabled then
                            "Sysfs USB/modem path under /sys/devices/."

                         else
                            ""
                        )
                    ]
                , button [ type_ "submit", class "action-btn", disabled isBusy ] [ text "Apply Cellular" ]
                ]
            ]
        ]



-- TAB 2: WI-FI (NETWORKS & ETHERNET PORTS)


viewWifiTab : Model -> Html Msg
viewWifiTab model =
    let
        isBusy =
            model.inFlight > 0

        loadedSnap =
            case model.networks of
                Loaded s ->
                    Just s

                _ ->
                    Nothing
    in
    div []
        [ section [ class "section", attribute "aria-label" "Wi-Fi networks" ]
            [ div [ class "section-head" ]
                [ h2 [ class "section-title" ] [ text "Wi-Fi Networks" ]
                , div [ class "head-actions" ]
                    [ button [ type_ "button", class "text-link", onClick RefreshNetworks, disabled isBusy ]
                        [ text "Refresh" ]
                    , if model.networkForm == Nothing then
                        div [ class "quick-add-group" ]
                            [ button [ type_ "button", class "subtle-btn", onClick (OpenNewNetworkForm "main"), disabled isBusy ]
                                [ text "+ Add Network" ]
                            , button [ type_ "button", class "subtle-btn quick-add-iot", onClick (OpenNewNetworkForm "iot"), disabled isBusy ]
                                [ text "+ Add IoT" ]
                            , button [ type_ "button", class "subtle-btn quick-add-guest", onClick (OpenNewNetworkForm "guest"), disabled isBusy ]
                                [ text "+ Add Guest" ]
                            ]

                      else
                        text ""
                    ]
                ]
            , case model.networkForm of
                Just form ->
                    viewNetworkForm model.expertMode isBusy form

                Nothing ->
                    text ""
            , case model.networks of
                NotAsked ->
                    div [ class "empty-line" ] [ text "Loading Wi-Fi networks…" ]

                Loading ->
                    div [ class "empty-line" ] [ text "Loading Wi-Fi networks…" ]

                Failed err ->
                    div [ class "empty-line" ] [ text err ]

                Loaded snap ->
                    if List.isEmpty snap.networks then
                        div [ class "empty-line" ] [ text "No Wi-Fi networks configured yet." ]

                    else
                        let
                            isOnlyNetwork =
                                List.length snap.networks <= 1
                        in
                        div [ class "wifi-card-list" ]
                            (List.map (viewNetworkCard model.expertMode isBusy isOnlyNetwork model.confirmDeleteNetwork) snap.networks)
            ]
        , section [ class "section", attribute "aria-label" "Ethernet port assignment" ]
            [ div [ class "section-head" ]
                [ h2 [ class "section-title" ] [ text "Ethernet Port Assignment" ] ]
            , case loadedSnap of
                Nothing ->
                    case model.networks of
                        Failed err ->
                            div [ class "empty-line" ] [ text err ]

                        _ ->
                            div [ class "empty-line" ] [ text "Loading Ethernet ports…" ]

                Just snap ->
                    if List.isEmpty snap.wires then
                        div [ class "empty-line" ] [ text "No WIREs enrolled yet." ]

                    else
                        div []
                            (List.map (viewWirePortsCard isBusy snap.networks model.manualPortInputs model.manualPortNetworks) snap.wires)
            ]
        ]


viewNetworkCard : Bool -> Bool -> Bool -> Maybe String -> NetworkSummary -> Html Msg
viewNetworkCard expertMode isBusy isOnlyNetwork confirmDelete net =
    let
        isConfirming =
            confirmDelete == Just net.name

        portChips =
            List.map
                (\ap ->
                    let
                        labelWire =
                            if String.isEmpty ap.wireName then
                                ap.wireId

                            else
                                ap.wireName
                    in
                    span [ class "chip" ] [ text (labelWire ++ ": " ++ ap.portName) ]
                )
                net.assignedPorts

        kind =
            normalizeNetworkKind net.kind

        vlanBadgeText =
            if net.vlan > 0 then
                "VLAN " ++ String.fromInt net.vlan

            else
                "Default VLAN"

        vlanSubnetBadge =
            case net.ipv4Subnet of
                Just subnet ->
                    if String.isEmpty (String.trim subnet) then
                        vlanBadgeText

                    else
                        vlanBadgeText ++ " · " ++ subnet

                Nothing ->
                    vlanBadgeText

        policyTags =
            case kind of
                "iot" ->
                    List.filterMap identity
                        [ if net.allowFromMain then
                            Just (span [ class "policy-tag" ] [ text "Main → IoT" ])

                          else
                            Nothing
                        , if net.mdnsReflect then
                            Just (span [ class "policy-tag" ] [ text "mDNS" ])

                          else
                            Nothing
                        , if not net.internet then
                            Just (span [ class "policy-tag policy-local-only" ] [ text "Local only" ])

                          else
                            Nothing
                        ]

                "guest" ->
                    List.filterMap identity
                        [ Just
                            (if net.internet then
                                span [ class "policy-tag" ] [ text "Internet only" ]

                             else
                                span [ class "policy-tag policy-local-only" ] [ text "Local only" ]
                            )
                        , if net.isolate then
                            Just (span [ class "policy-tag" ] [ text "Clients isolated" ])

                          else
                            Nothing
                        ]

                _ ->
                    if not net.internet then
                        [ span [ class "policy-tag policy-local-only" ] [ text "Local only" ] ]

                    else
                        []
    in
    div [ class "wifi-card" ]
        [ div [ class "wifi-card-head" ]
            [ div [ class "wifi-card-main" ]
                [ div [ class "wifi-card-title" ]
                    [ strong [] [ text net.name ]
                    , span [ class ("pill pill-kind-" ++ kind) ] [ text (networkKindLabel kind) ]
                    ]
                , div [ class "wifi-card-meta" ]
                    ([ span [] [ text (securityLabel net.security) ]
                     , span [ class "mono" ] [ text (powerDisplay net) ]
                     ]
                        ++ policyTags
                    )
                , if expertMode then
                    div [ class "wifi-card-badges" ]
                        [ span [ class "pill pill-info" ] [ text vlanSubnetBadge ]
                        , span [ class "pill pill-info" ] [ text (formatBands net.bands) ]
                        , if net.isolate then
                            span [ class "pill pill-warn" ] [ text "Isolated" ]

                          else
                            text ""
                        ]

                  else
                    text ""
                , if List.isEmpty portChips then
                    text ""

                  else
                    div [ class "wifi-chips" ] portChips
                ]
            , div [ class "wifi-card-actions" ]
                [ if isConfirming then
                    div [ class "confirm-group" ]
                        [ span [ class "confirm-label" ] [ text "Delete network?" ]
                        , button
                            [ type_ "button"
                            , class "danger-btn"
                            , disabled isBusy
                            , onClick (ConfirmDeleteNetwork net.name)
                            ]
                            [ text "Delete" ]
                        , button
                            [ type_ "button"
                            , class "text-link"
                            , onClick CancelDeleteNetwork
                            ]
                            [ text "Cancel" ]
                        ]

                  else
                    div [ class "inline-actions" ]
                        [ button
                            [ type_ "button"
                            , class "text-link"
                            , disabled isBusy
                            , onClick (OpenEditNetworkForm net)
                            ]
                            [ text "Edit" ]
                        , button
                            [ type_ "button"
                            , class "text-link danger"
                            , disabled (isBusy || isOnlyNetwork)
                            , title
                                (if isOnlyNetwork then
                                    "At least one Wi-Fi network must remain configured."

                                 else
                                    "Delete this Wi-Fi network"
                                )
                            , onClick (AskDeleteNetwork net.name)
                            ]
                            [ text "Delete" ]
                        ]
                ]
            ]
        ]


viewNetworkForm : Bool -> Bool -> NetworkForm -> Html Msg
viewNetworkForm expertMode isBusy f =
    let
        isEditing =
            f.originalName /= Nothing

        kind =
            normalizeNetworkKind f.kind

        headingText =
            case f.originalName of
                Just orig ->
                    "Edit Wi-Fi Network — " ++ orig

                Nothing ->
                    case kind of
                        "iot" ->
                            "Add IoT Network"

                        "guest" ->
                            "Add Guest Network"

                        _ ->
                            "Add Wi-Fi Network"

        namePlaceholder =
            case kind of
                "iot" ->
                    "e.g. Home IoT"

                "guest" ->
                    "e.g. Home Guest"

                _ ->
                    "e.g. Home Wi-Fi"

        passRequired =
            not (isEditing && f.hasPassphrase)

        passPlaceholder =
            if isEditing && f.hasPassphrase then
                "Leave blank to keep current"

            else
                "8–63 characters"

        secretRequired =
            not (isEditing && f.hasRadiusSecret)

        secretPlaceholder =
            if isEditing && f.hasRadiusSecret then
                "Leave blank to keep current"

            else
                "RADIUS shared secret"

        kindButton value labelText =
            let
                isActive =
                    kind == value
            in
            button
                [ type_ "button"
                , classList
                    [ ( "kind-btn", True )
                    , ( "kind-" ++ value, True )
                    , ( "active", isActive )
                    ]
                , attribute "aria-pressed"
                    (if isActive then
                        "true"

                     else
                        "false"
                    )
                , onClick (UpdateNetworkKind value)
                ]
                [ text labelText ]
    in
    div [ class "network-form-panel" ]
        [ div [ class "network-form-head" ]
            [ h3 [ class "section-title" ] [ text headingText ]
            , button [ type_ "button", class "text-link", onClick CancelNetworkForm ] [ text "Cancel" ]
            ]
        , form [ class "form-grid", onSubmit SubmitNetworkForm, attribute "autocomplete" "off" ]
            [ div [ class "detail-row" ]
                [ span [ class "detail-key" ] [ text "Network Type" ]
                , div [ class "detail-val" ]
                    [ div [ class "kind-picker", attribute "role" "group", attribute "aria-label" "Network type" ]
                        [ kindButton "main" "Main"
                        , kindButton "iot" "IoT"
                        , kindButton "guest" "Guest"
                        ]
                    , div [ class ("kind-summary kind-summary-" ++ kind) ]
                        [ text (networkKindSummary kind) ]
                    ]
                ]
            , detailInput "net-name" "Network Name (SSID)" f.name namePlaceholder UpdateNetworkName True Nothing (Just 32) "text"
            , detailSelect "net-sec"
                "Security"
                f.security
                UpdateNetworkSecurity
                [ ( "sae-mixed", "WPA2 / WPA3 (Recommended)" )
                , ( "sae", "WPA3 Personal" )
                , ( "psk2", "WPA2 Personal" )
                , ( "wpa3-mixed", "WPA2 / WPA3 Enterprise (802.1X)" )
                , ( "wpa3", "WPA3 Enterprise (802.1X)" )
                , ( "wpa2", "WPA2 Enterprise (802.1X)" )
                , ( "none", "Open (No password)" )
                ]
            , if isPskSecurity f.security then
                detailInputMono "net-pass" "Password" f.passphrase passPlaceholder UpdateNetworkPassphrase passRequired Nothing (Just 63) "password"

              else if isEnterpriseSecurity f.security then
                div []
                    [ detailInputMono "net-radius-server" "RADIUS Server" f.radiusServer "192.0.2.10 or radius.example.com" UpdateNetworkRadiusServer True Nothing Nothing "text"
                    , detailInputMono "net-radius-port" "RADIUS Port" f.radiusPort "1812" UpdateNetworkRadiusPort False Nothing Nothing "number"
                    , detailInputMono "net-radius-secret" "RADIUS Secret" f.radiusSecret secretPlaceholder UpdateNetworkRadiusSecret secretRequired Nothing (Just 128) "password"
                    ]

              else
                text ""
            , detailSelect "net-txpower"
                "Transmit Power"
                f.txpower
                UpdateNetworkTxpower
                [ ( "auto", "Auto" )
                , ( "low", "Low" )
                , ( "medium", "Medium" )
                , ( "high", "High" )
                ]
            , if expertMode then
                div [ class "network-form-expert" ]
                    [ div [ class "detail-row" ]
                        [ span [ class "detail-key" ] [ text "Internet Access" ]
                        , div [ class "option-group" ]
                            [ viewToggle f.internet "Allow Internet access" ToggleNetworkInternet False ]
                        ]
                    , if kind == "iot" then
                        div []
                            [ div [ class "detail-row" ]
                                [ span [ class "detail-key" ] [ text "mDNS Discovery" ]
                                , div [ class "option-group" ]
                                    [ viewToggle f.mdnsReflect "mDNS discovery (AirPlay / HomeKit / Cast)" ToggleNetworkMdnsReflect False ]
                                ]
                            , div [ class "detail-row" ]
                                [ span [ class "detail-key" ] [ text "Inter-VLAN Access" ]
                                , div [ class "option-group" ]
                                    [ viewToggle f.allowFromMain "Allow Main → IoT access" ToggleNetworkAllowFromMain False ]
                                ]
                            ]

                      else
                        text ""
                    , detailInputMono "net-txpower-dbm" "Exact Power (dBm)" f.txpowerDbm "Optional (1–30, overrides preset)" UpdateNetworkTxpowerDbm False Nothing Nothing "number"
                    , div [ class "detail-row" ]
                        [ span [ class "detail-key" ] [ text "Bands" ]
                        , div [ class "option-group" ]
                            [ viewToggle (List.member "2g" f.bands) "2.4 GHz (2g)" (ToggleNetworkBand "2g") False
                            , viewToggle (List.member "5g" f.bands) "5 GHz (5g)" (ToggleNetworkBand "5g") False
                            , viewToggle (List.member "6g" f.bands) "6 GHz (6g)" (ToggleNetworkBand "6g") False
                            ]
                        ]
                    , detailInputMono "net-vlan" "VLAN ID" f.vlan "Optional (2–4094, auto-assigned if blank)" UpdateNetworkVlan False Nothing Nothing "number"
                    , div [ class "detail-row" ]
                        [ span [ class "detail-key" ] [ text "Client Isolation" ]
                        , div [ class "option-group" ]
                            [ viewToggle f.isolate "Isolate clients from each other" ToggleNetworkIsolate False ]
                        ]
                    ]

              else
                text ""
            , div [ class "form-actions" ]
                [ button [ type_ "button", class "subtle-btn", onClick CancelNetworkForm, disabled isBusy ]
                    [ text "Cancel" ]
                , button [ type_ "submit", class "action-btn", disabled isBusy ]
                    [ text "Save" ]
                ]
            ]
        ]


viewWirePortsCard : Bool -> List NetworkSummary -> Dict String String -> Dict String String -> NetworkWireSummary -> Html Msg
viewWirePortsCard isBusy networks manualInputs manualNetworks wire =
    let
        ports =
            portsForWire wire

        manualPort =
            Dict.get wire.wireId manualInputs |> Maybe.withDefault ""

        manualNet =
            Dict.get wire.wireId manualNetworks |> Maybe.withDefault ""

        networkOptions currentVal =
            option [ value "", selected (currentVal == "") ] [ text "Default / Unassigned" ]
                :: List.map
                    (\net ->
                        option [ value net.name, selected (currentVal == net.name) ] [ text net.name ]
                    )
                    networks
    in
    div [ class "port-wire-card" ]
        [ div [ class "port-wire-head" ]
            [ div [ class "port-wire-title" ]
                [ strong [ class "mono" ] [ text (wireDisplayName wire.name wire.wireId) ]
                , if not (String.isEmpty wire.name) && wire.name /= wire.wireId then
                    span [ class "row-sub mono" ] [ text wire.wireId ]

                  else
                    text ""
                , if wire.connected then
                    span [ class "pill pill-ok" ] [ text "online" ]

                  else
                    span [ class "pill pill-info" ] [ text "offline" ]
                ]
            , div [ class "port-wire-meta mono" ]
                [ case wire.board of
                    Just b ->
                        span [] [ text b ]

                    Nothing ->
                        text ""
                , case wire.wanPort of
                    Just wp ->
                        span [] [ text ("WAN: " ++ wp) ]

                    Nothing ->
                        text ""
                ]
            ]
        , if List.isEmpty ports then
            div [ class "row-sub" ] [ text "No Ethernet ports discovered yet." ]

          else
            div [ class "port-grid" ]
                (List.map
                    (\p ->
                        let
                            currentNet =
                                Dict.get p wire.portAssignments |> Maybe.withDefault ""

                            selectId =
                                "port-" ++ wire.wireId ++ "-" ++ p
                        in
                        div [ class "port-cell" ]
                            [ label [ class "port-label", for selectId ] [ text p ]
                            , select
                                [ id selectId
                                , class "port-select"
                                , value currentNet
                                , disabled isBusy
                                , onInput (AssignNetworkPort wire.wireId p)
                                ]
                                (networkOptions currentNet)
                            ]
                    )
                    ports
                )
        , if List.isEmpty wire.availablePorts then
            form [ class "manual-port-form", onSubmit (SubmitManualPort wire.wireId), attribute "autocomplete" "off" ]
                [ div [ class "manual-port-field" ]
                    [ label [ class "port-label", for ("manual-port-" ++ wire.wireId) ] [ text "Assign port by name" ]
                    , input
                        [ id ("manual-port-" ++ wire.wireId)
                        , type_ "text"
                        , class "compact-input"
                        , placeholder "e.g. lan1"
                        , value manualPort
                        , onInput (UpdateManualPortName wire.wireId)
                        , required True
                        ]
                        []
                    ]
                , div [ class "manual-port-field" ]
                    [ label [ class "port-label", for ("manual-net-" ++ wire.wireId) ] [ text "Network" ]
                    , select
                        [ id ("manual-net-" ++ wire.wireId)
                        , class "port-select"
                        , value manualNet
                        , onInput (UpdateManualPortNetwork wire.wireId)
                        ]
                        (networkOptions manualNet)
                    ]
                , button [ type_ "submit", class "subtle-btn", disabled isBusy ] [ text "Assign" ]
                ]

          else
            text ""
        ]



-- TAB 3: FABRIC & BACKHAUL


viewFabricTab : Model -> Html Msg
viewFabricTab model =
    let
        isBusy =
            model.inFlight > 0
    in
    div []
        [ section [ class "section", attribute "aria-label" "Fabric" ]
            [ div [ class "section-head" ]
                [ h2 [ class "section-title" ] [ text "Pending Adoptions" ]
                , button [ type_ "button", class "text-link", onClick RefreshFabric, disabled isBusy ]
                    [ text "Refresh" ]
                ]
            , case model.fabric of
                NotAsked ->
                    div [ class "empty-line" ] [ text "Loading fabric status…" ]

                Loading ->
                    div [ class "empty-line" ] [ text "Loading fabric status…" ]

                Failed err ->
                    div [ class "empty-line" ] [ text err ]

                Loaded fab ->
                    if List.isEmpty fab.pending then
                        div [ class "empty-line" ] [ text "No WIREs awaiting adoption." ]

                    else
                        div [ class "table-wrap" ]
                            [ table [ class "data-table" ]
                                [ thead []
                                    [ tr []
                                        [ th [] [ text "WIRE" ]
                                        , th [] [ text "Fingerprint" ]
                                        , th [] [ text "Port" ]
                                        , th [] [ text "Reported By" ]
                                        , th [] [ text "" ]
                                        ]
                                    ]
                                , tbody []
                                    (List.map
                                        (\p ->
                                            tr []
                                                [ td [ class "mono" ]
                                                    [ text p.wireId
                                                    , div [ class "cell-note" ] [ text (shortTimestamp p.lastSeen) ]
                                                    ]
                                                , td [ class "mono muted", title p.fingerprint ]
                                                    [ text (truncateStr 18 p.fingerprint) ]
                                                , td [ class "mono" ] [ text (nonEmptyOrDash p.observedPort) ]
                                                , td [ class "mono muted" ] [ text (nonEmptyOrDash p.reportedBy) ]
                                                , td [ class "actions-cell" ]
                                                    [ button
                                                        [ type_ "button"
                                                        , class "action-btn"
                                                        , disabled isBusy
                                                        , onClick (ApproveWire p.wireId)
                                                        ]
                                                        [ text "Approve" ]
                                                    ]
                                                ]
                                        )
                                        fab.pending
                                    )
                                ]
                            ]
            ]
        , case model.fabric of
            Loaded fab ->
                div []
                    [ viewApprovedWiresSection fab model
                    , if List.isEmpty fab.alerts then
                        text ""

                      else
                        viewFabricAlertsSection fab.alerts
                    ]

            _ ->
                text ""
        , viewBackhaulSection model
        ]


viewApprovedWiresSection : FabricStatus -> Model -> Html Msg
viewApprovedWiresSection fab model =
    let
        isBusy =
            model.inFlight > 0

        verText =
            case fab.wiresVersion of
                Just v ->
                    "wires v" ++ String.fromInt v

                Nothing ->
                    "no signed list"
    in
    section [ class "section", attribute "aria-label" "Approved WIREs" ]
        [ div [ class "section-head" ]
            [ h2 [ class "section-title" ] [ text "Approved WIREs" ]
            , span [ class "header-meta mono" ] [ text verText ]
            ]
        , if List.isEmpty fab.approved then
            div [ class "empty-line" ] [ text "No approved WIREs." ]

          else
            div [ class "table-wrap" ]
                [ table [ class "data-table" ]
                    [ thead []
                        [ tr []
                            [ th [] [ text "WIRE" ]
                            , th [] [ text "Role" ]
                            , th [] [ text "Uplink" ]
                            , th [] [ text "Cost" ]
                            , th [] [ text "Hops" ]
                            , th [] [ text "" ]
                            ]
                        ]
                    , tbody []
                        (List.concatMap
                            (\aw ->
                                let
                                    live =
                                        Dict.get aw.wireId fab.wires

                                    rootBadge =
                                        case live |> Maybe.andThen .isRoot of
                                            Just True ->
                                                span [ class "pill pill-ok" ] [ text "root" ]

                                            Just False ->
                                                span [ class "pill pill-info" ] [ text "leaf/relay" ]

                                            Nothing ->
                                                span [ class "muted" ] [ text "—" ]

                                    uplinkText =
                                        live |> Maybe.andThen .uplinkState |> Maybe.withDefault "—"

                                    costText =
                                        live |> Maybe.andThen .pathCost |> Maybe.map String.fromInt |> Maybe.withDefault "—"

                                    hopsText =
                                        live |> Maybe.andThen .hopCount |> Maybe.map String.fromInt |> Maybe.withDefault "—"

                                    confirmingRevoke =
                                        model.confirmRevokeWire == Just aw.wireId

                                    armingThis =
                                        case model.armPortForm of
                                            Just af ->
                                                if af.wireId == aw.wireId then
                                                    Just af

                                                else
                                                    Nothing

                                            Nothing ->
                                                Nothing

                                    mainRow =
                                        tr []
                                            [ td [ class "mono" ]
                                                [ text aw.wireId
                                                , div [ class "cell-note" ]
                                                    [ text ("by " ++ aw.approvedBy ++ " · " ++ shortTimestamp aw.approvedAt) ]
                                                ]
                                            , td [] [ rootBadge ]
                                            , td [ class "mono" ] [ text uplinkText ]
                                            , td [ class "mono" ] [ text costText ]
                                            , td [ class "mono" ] [ text hopsText ]
                                            , td [ class "actions-cell" ]
                                                [ if confirmingRevoke then
                                                    div [ class "confirm-group" ]
                                                        [ span [ class "confirm-label" ] [ text "Confirm revoke?" ]
                                                        , button
                                                            [ type_ "button"
                                                            , class "danger-btn"
                                                            , disabled isBusy
                                                            , onClick (ConfirmRevokeWire aw.wireId)
                                                            ]
                                                            [ text "Revoke" ]
                                                        , button
                                                            [ type_ "button"
                                                            , class "text-link"
                                                            , onClick CancelRevokeWire
                                                            ]
                                                            [ text "Cancel" ]
                                                        ]

                                                  else
                                                    div [ class "inline-actions" ]
                                                        [ button
                                                            [ type_ "button"
                                                            , class "text-link"
                                                            , disabled isBusy
                                                            , onClick (OpenArmPort aw.wireId)
                                                            ]
                                                            [ text "Arm port" ]
                                                        , button
                                                            [ type_ "button"
                                                            , class "text-link danger"
                                                            , disabled isBusy
                                                            , onClick (AskRevokeWire aw.wireId)
                                                            ]
                                                            [ text "Revoke" ]
                                                        ]
                                                ]
                                            ]
                                in
                                case armingThis of
                                    Nothing ->
                                        [ mainRow ]

                                    Just af ->
                                        [ mainRow
                                        , tr [ class "sub-row" ]
                                            [ td [ colspan 6 ]
                                                [ form [ class "inline-form-bar", onSubmit SubmitArmPort ]
                                                    [ span [ class "detail-key" ] [ text "Arm port" ]
                                                    , input
                                                        [ type_ "text"
                                                        , class "compact-input"
                                                        , placeholder "e.g. lan2"
                                                        , value af.portName
                                                        , onInput UpdateArmPortName
                                                        , required True
                                                        ]
                                                        []
                                                    , input
                                                        [ type_ "number"
                                                        , class "compact-input narrow"
                                                        , placeholder "60"
                                                        , value af.durationS
                                                        , onInput UpdateArmPortDuration
                                                        ]
                                                        []
                                                    , span [ class "row-sub" ] [ text "sec" ]
                                                    , button [ type_ "submit", class "subtle-btn", disabled isBusy ] [ text "Arm" ]
                                                    , button [ type_ "button", class "text-link", onClick CancelArmPort ] [ text "Cancel" ]
                                                    ]
                                                ]
                                            ]
                                        ]
                            )
                            fab.approved
                        )
                    ]
                ]
        ]


viewFabricAlertsSection : List FabricAlert -> Html Msg
viewFabricAlertsSection alerts =
    section [ class "section", attribute "aria-label" "Recent fabric events" ]
        [ div [ class "section-head" ]
            [ h2 [ class "section-title" ] [ text "Recent Fabric Alerts" ] ]
        , div []
            (List.map
                (\a ->
                    div [ class "row" ]
                        [ div [ class "row-main" ]
                            [ div [ class "row-title" ] [ text a.message ]
                            , div [ class "row-sub mono" ] [ text a.wireId ]
                            ]
                        , div [ class "row-meta mono" ] [ text (shortTimestamp a.at) ]
                        ]
                )
                (List.take 20 alerts)
            )
        ]


viewBackhaulSection : Model -> Html Msg
viewBackhaulSection model =
    let
        isBusy =
            model.inFlight > 0
    in
    section [ class "section", attribute "aria-label" "Wireless backhaul and meshing" ]
        [ div [ class "section-head" ]
            [ h2 [ class "section-title" ] [ text "Wireless Backhaul & Meshing" ] ]
        , case model.backhaul of
            NotAsked ->
                div [ class "empty-line" ] [ text "Loading backhaul status…" ]

            Loading ->
                div [ class "empty-line" ] [ text "Loading backhaul status…" ]

            Failed err ->
                div [ class "empty-line" ] [ text err ]

            Loaded bh ->
                let
                    wireEntries =
                        Dict.toList bh.wires
                in
                div []
                    [ div [ class "detail-row" ]
                        [ span [ class "detail-key" ] [ text "Meshing" ]
                        , div [ class "option-group" ]
                            [ viewToggle bh.meshing
                                (if bh.meshing then
                                    "Enabled site-wide"

                                 else
                                    "Disabled site-wide"
                                )
                                (ToggleMeshing (not bh.meshing))
                                isBusy
                            ]
                        ]
                    , div [ class "detail-row" ]
                        [ span [ class "detail-key" ] [ text "DPP C-sign" ]
                        , span [ class "detail-val mono muted", title bh.dppCsign ]
                            [ text (truncateStr 32 bh.dppCsign) ]
                        ]
                    , h3 [ class "subsection-title" ] [ span [] [ text "Per-WIRE Backhaul" ] ]
                    , if List.isEmpty wireEntries then
                        div [ class "empty-line" ] [ text "No connected WIREs reporting backhaul status." ]

                      else
                        div [ class "table-wrap" ]
                            [ table [ class "data-table" ]
                                [ thead []
                                    [ tr []
                                        [ th [] [ text "WIRE" ]
                                        , th [] [ text "Parent" ]
                                        , th [] [ text "PHY Rate" ]
                                        , th [] [ text "Channel" ]
                                        , th [] [ text "Peers" ]
                                        ]
                                    ]
                                , tbody []
                                    (List.map
                                        (\( wid, info ) ->
                                            tr []
                                                [ td [ class "mono" ] [ text wid ]
                                                , td [ class "mono" ] [ text (Maybe.withDefault "—" info.parentWireId) ]
                                                , td [ class "mono" ]
                                                    [ text
                                                        (info.phyRateMbps
                                                            |> Maybe.map (\r -> String.fromInt r ++ " Mbps")
                                                            |> Maybe.withDefault "—"
                                                        )
                                                    ]
                                                , td [ class "mono" ]
                                                    [ text
                                                        (case ( info.channel, info.freqMhz ) of
                                                            ( Just ch, _ ) ->
                                                                "ch " ++ String.fromInt ch

                                                            ( Nothing, Just f ) ->
                                                                String.fromInt f ++ " MHz"

                                                            _ ->
                                                                "—"
                                                        )
                                                    ]
                                                , td [ class "mono" ]
                                                    [ text
                                                        (info.peersCount
                                                            |> Maybe.map String.fromInt
                                                            |> Maybe.withDefault "—"
                                                        )
                                                    ]
                                                ]
                                        )
                                        wireEntries
                                    )
                                ]
                            ]
                    , h3 [ class "subsection-title" ] [ span [] [ text "Recent DPP Relay Events" ] ]
                    , if List.isEmpty bh.dppRelayEvents then
                        div [ class "empty-line" ] [ text "No recent DPP relay frames." ]

                      else
                        div [ class "table-wrap" ]
                            [ table [ class "data-table" ]
                                [ thead []
                                    [ tr []
                                        [ th [] [ text "Time" ]
                                        , th [] [ text "WIRE" ]
                                        , th [] [ text "Enrollee MAC" ]
                                        , th [] [ text "Freq" ]
                                        , th [] [ text "Type" ]
                                        , th [] [ text "Method" ]
                                        ]
                                    ]
                                , tbody []
                                    (List.map
                                        (\ev ->
                                            tr []
                                                [ td [ class "mono muted" ] [ text (shortTimestamp ev.at) ]
                                                , td [ class "mono" ] [ text ev.wireId ]
                                                , td [ class "mono" ] [ text ev.frame.enrolleeMac ]
                                                , td [ class "mono" ] [ text (String.fromInt ev.frame.freqMhz ++ " MHz") ]
                                                , td [ class "mono" ] [ text (String.fromInt ev.frame.frameType) ]
                                                , td [ class "mono muted" ] [ text (nonEmptyOrDash ev.frame.bootstrapMethod) ]
                                                ]
                                        )
                                        (List.take 25 bh.dppRelayEvents)
                                    )
                                ]
                            ]
                    ]
        ]



-- TAB 3: RF & ROAMING


viewRfTab : Model -> Html Msg
viewRfTab model =
    let
        isBusy =
            model.inFlight > 0
    in
    div []
        [ section [ class "section", attribute "aria-label" "RF plan" ]
            [ div [ class "section-head" ]
                [ h2 [ class "section-title" ] [ text "RF Plan" ]
                , div [ class "head-actions" ]
                    [ button [ type_ "button", class "text-link", disabled isBusy, onClick RefreshRf ] [ text "Refresh" ]
                    , button [ type_ "button", class "subtle-btn", disabled isBusy, onClick (ReplanRf False) ] [ text "Re-plan" ]
                    , button [ type_ "button", class "danger-btn", disabled isBusy, onClick (ReplanRf True) ] [ text "Force Re-plan" ]
                    ]
                ]
            , case model.rf of
                NotAsked ->
                    div [ class "empty-line" ] [ text "Loading RF plan…" ]

                Loading ->
                    div [ class "empty-line" ] [ text "Loading RF plan…" ]

                Failed err ->
                    div [ class "empty-line" ] [ text err ]

                Loaded rf ->
                    div []
                        [ case rf.plan of
                            Nothing ->
                                div [ class "empty-line" ] [ text "No RF plan computed yet. Click Re-plan to generate one." ]

                            Just plan ->
                                let
                                    rows =
                                        plan.assignments
                                            |> Dict.toList
                                            |> List.concatMap
                                                (\( wid, radios ) ->
                                                    radios
                                                        |> Dict.toList
                                                        |> List.map (\( rname, assign ) -> ( wid, rname, assign ))
                                                )

                                    bhText =
                                        case ( plan.backhaulChannel, plan.backhaulBand ) of
                                            ( Just ch, Just band ) ->
                                                "ch " ++ String.fromInt ch ++ " (" ++ band ++ ")"

                                            ( Just ch, Nothing ) ->
                                                "ch " ++ String.fromInt ch

                                            ( Nothing, Just band ) ->
                                                band

                                            _ ->
                                                "—"
                                in
                                div []
                                    [ detailStatic "Plan Version" ("v" ++ String.fromInt plan.version) "mono"
                                    , detailStatic "Computed At" (shortTimestamp plan.computedAt) "mono muted"
                                    , detailStatic "Backhaul" bhText "mono"
                                    , detailStatic "Survey Reports" (String.fromInt (List.length rf.telemetry) ++ " WIRE" ++ plural (List.length rf.telemetry)) "mono muted"
                                    , if List.isEmpty rows then
                                        div [ class "empty-line" ] [ text "No radio assignments in plan." ]

                                      else
                                        div [ class "table-wrap" ]
                                            [ table [ class "data-table" ]
                                                [ thead []
                                                    [ tr []
                                                        [ th [] [ text "WIRE" ]
                                                        , th [] [ text "Radio" ]
                                                        , th [] [ text "Channel" ]
                                                        , th [] [ text "HT Mode" ]
                                                        , th [] [ text "TX Power" ]
                                                        ]
                                                    ]
                                                , tbody []
                                                    (List.map
                                                        (\( wid, rname, a ) ->
                                                            tr []
                                                                [ td [ class "mono" ] [ text wid ]
                                                                , td [ class "mono" ] [ text rname ]
                                                                , td [ class "mono" ] [ text (String.fromInt a.channel) ]
                                                                , td [ class "mono muted" ] [ text a.htmode ]
                                                                , td [ class "mono" ] [ text (String.fromInt a.txpowerDbm ++ " dBm") ]
                                                                ]
                                                        )
                                                        rows
                                                    )
                                                ]
                                            ]
                                    ]
                        ]
            ]
        , case model.rf of
            Loaded rf ->
                viewRoamingSummarySection rf.roamingSummary

            _ ->
                text ""
        ]


viewRoamingSummarySection : Dict String WireRoamingSummary -> Html Msg
viewRoamingSummarySection roamingMap =
    let
        entries =
            Dict.toList roamingMap
    in
    section [ class "section", attribute "aria-label" "802.11r/k/v Roaming Summary" ]
        [ div [ class "section-head" ]
            [ h2 [ class "section-title" ] [ text "802.11r / k / v Roaming Summary" ] ]
        , if List.isEmpty entries then
            div [ class "empty-line" ] [ text "No roaming summary available yet." ]

          else
            div []
                (List.map
                    (\( wid, ws ) ->
                        let
                            bssRows =
                                ws.bss
                                    |> Dict.toList
                                    |> List.concatMap
                                        (\( radio, ssidMap ) ->
                                            ssidMap
                                                |> Dict.toList
                                                |> List.map (\( ssid, bss ) -> ( radio, ssid, bss ))
                                        )
                        in
                        div [ class "roaming-card" ]
                            [ div [ class "subsection-title" ]
                                [ span [ class "mono" ] [ text wid ]
                                , span [ class "mono" ]
                                    [ span
                                        [ class
                                            (if ws.usteerEnabled then
                                                "pill pill-ok"

                                             else
                                                "pill pill-info"
                                            )
                                        ]
                                        [ text
                                            (if ws.usteerEnabled then
                                                "usteer on · " ++ String.fromInt (List.length ws.usteerPeerAddrs) ++ " peer" ++ plural (List.length ws.usteerPeerAddrs)

                                             else
                                                "usteer off"
                                            )
                                        ]
                                    ]
                                ]
                            , if not (List.isEmpty ws.usteerSsids) || not (List.isEmpty ws.usteerPeerAddrs) then
                                div [ class "row-sub mono", style "padding" "0.4rem 0" ]
                                    [ text
                                        (String.join " · "
                                            (List.filter (not << String.isEmpty)
                                                [ if List.isEmpty ws.usteerSsids then
                                                    ""

                                                  else
                                                    "SSIDs: " ++ String.join ", " ws.usteerSsids
                                                , if List.isEmpty ws.usteerPeerAddrs then
                                                    ""

                                                  else
                                                    "Peers: " ++ String.join ", " ws.usteerPeerAddrs
                                                ]
                                            )
                                        )
                                    ]

                              else
                                text ""
                            , if List.isEmpty bssRows then
                                div [ class "empty-line" ] [ text "No BSS entries." ]

                              else
                                div [ class "table-wrap" ]
                                    [ table [ class "data-table" ]
                                        [ thead []
                                            [ tr []
                                                [ th [] [ text "Radio" ]
                                                , th [] [ text "SSID" ]
                                                , th [] [ text "Mobility Domain" ]
                                                , th [] [ text "Key Mgmt" ]
                                                , th [] [ text "r0kh" ]
                                                , th [] [ text "r1kh" ]
                                                , th [] [ text "RRM" ]
                                                ]
                                            ]
                                        , tbody []
                                            (List.map
                                                (\( radio, ssid, bss ) ->
                                                    tr []
                                                        [ td [ class "mono" ] [ text radio ]
                                                        , td []
                                                            [ text ssid
                                                            , div [ class "cell-note mono" ] [ text bss.macaddr ]
                                                            ]
                                                        , td [ class "mono" ] [ text bss.mobilityDomain ]
                                                        , td [ class "mono muted" ] [ text bss.wpaKeyMgmt ]
                                                        , td [ class "mono" ] [ text (String.fromInt bss.r0khCount) ]
                                                        , td [ class "mono" ] [ text (String.fromInt bss.r1khCount) ]
                                                        , td [ class "mono" ] [ text (String.fromInt bss.rrmNeighborsCount) ]
                                                        ]
                                                )
                                                bssRows
                                            )
                                        ]
                                    ]
                            ]
                    )
                    entries
                )
        ]



-- TAB 4: UPGRADES


viewUpgradesTab : Model -> Html Msg
viewUpgradesTab model =
    let
        uf =
            model.upgradeForm

        isBusy =
            model.inFlight > 0
    in
    div []
        [ section [ class "section", attribute "aria-label" "Start rolling upgrade" ]
            [ div [ class "section-head" ]
                [ h2 [ class "section-title" ] [ text "Start Rolling Upgrade" ] ]
            , p [ class "section-note" ]
                [ text "Images are verified against P-384 cosign signatures and rolled out deepest-first in waves (leaf WIREs before parents and root), pausing for a health gate after each wave." ]
            , form [ class "form-grid", onSubmit SubmitStartUpgrade, attribute "autocomplete" "off" ]
                [ detailInputMono "upg-release" "Target Release" uf.targetRelease "e.g. 24.10.2" UpdateUpgradeRelease True Nothing Nothing "text"
                , detailInputMono "upg-asu" "ASU URL" uf.asuUrl "Optional (default configured ASU server)" UpdateUpgradeAsuUrl False Nothing Nothing "text"
                , detailInputMono "upg-pkgs" "Packages" uf.packages "Optional, comma-separated" UpdateUpgradePackages False Nothing Nothing "text"
                , div [ class "form-actions" ]
                    [ span [ class "row-sub" ]
                        [ text
                            (if hasActiveUpgrade model.upgrades then
                                "Polling active upgrade every 3s…"

                             else
                                ""
                            )
                        ]
                    , button [ type_ "submit", class "action-btn", disabled isBusy ] [ text "Start Upgrade" ]
                    ]
                ]
            ]
        , section [ class "section", attribute "aria-label" "Upgrade runs" ]
            [ div [ class "section-head" ]
                [ h2 [ class "section-title" ] [ text "Upgrade Runs" ]
                , button [ type_ "button", class "text-link", disabled isBusy, onClick RefreshUpgrades ]
                    [ text "Refresh" ]
                ]
            , case model.upgrades of
                NotAsked ->
                    div [ class "empty-line" ] [ text "Loading upgrade runs…" ]

                Loading ->
                    div [ class "empty-line" ] [ text "Loading upgrade runs…" ]

                Failed err ->
                    div [ class "empty-line" ] [ text err ]

                Loaded [] ->
                    div [ class "empty-line" ] [ text "No upgrade runs recorded." ]

                Loaded runs ->
                    div [] (List.map (viewUpgradeRun isBusy) runs)
            ]
        ]


viewUpgradeRun : Bool -> UpgradeRun -> Html Msg
viewUpgradeRun isBusy run =
    let
        active =
            isRunActive run

        stateLower =
            String.toLower run.state

        pct =
            if run.totalWaves <= 0 then
                if stateLower == "completed" || stateLower == "succeeded" then
                    100

                else
                    0

            else
                clamp 0 100 (round (100.0 * toFloat run.currentWave / toFloat run.totalWaves))

        fillClass =
            if stateLower == "completed" || stateLower == "succeeded" then
                "progress-fill done"

            else if stateLower == "failed" || stateLower == "aborted" then
                "progress-fill failed"

            else
                "progress-fill"

        pillClass =
            case stateLower of
                "completed" ->
                    "pill pill-ok"

                "succeeded" ->
                    "pill pill-ok"

                "failed" ->
                    "pill pill-err"

                "aborted" ->
                    "pill pill-warn"

                "running" ->
                    "pill pill-accent"

                _ ->
                    "pill pill-info"
    in
    div [ class "run-card" ]
        [ div [ class "run-head" ]
            [ div [ class "run-title" ]
                [ strong [ class "mono" ] [ text run.targetRelease ]
                , span [ class "mono muted" ] [ text run.runId ]
                , span [ class pillClass ] [ text run.state ]
                ]
            , if active then
                button
                    [ type_ "button"
                    , class "danger-btn"
                    , disabled isBusy
                    , onClick (AbortUpgrade run.runId)
                    ]
                    [ text "Abort" ]

              else
                text ""
            ]
        , div [ class "run-meta mono" ]
            [ text
                ("started "
                    ++ shortTimestamp run.startedAt
                    ++ (case run.finishedAt of
                            Just f ->
                                " · finished " ++ shortTimestamp f

                            Nothing ->
                                ""
                       )
                )
            ]
        , case run.error of
            Just errText ->
                if String.isEmpty errText then
                    text ""

                else
                    div [ class "cell-err mono" ] [ text errText ]

            Nothing ->
                text ""
        , div [ class "progress-row" ]
            [ div [ class "progress-track" ]
                [ div [ class fillClass, style "width" (String.fromInt pct ++ "%") ] [] ]
            , span [ class "progress-label" ]
                [ text ("wave " ++ String.fromInt run.currentWave ++ " / " ++ String.fromInt run.totalWaves) ]
            ]
        , if List.isEmpty run.wires then
            text ""

          else
            div [ class "table-wrap" ]
                [ table [ class "data-table" ]
                    [ thead []
                        [ tr []
                            [ th [] [ text "WIRE" ]
                            , th [] [ text "Wave" ]
                            , th [] [ text "State" ]
                            , th [] [ text "Version" ]
                            , th [] [ text "Error" ]
                            ]
                        ]
                    , tbody []
                        (List.map
                            (\w ->
                                let
                                    wState =
                                        String.toLower w.state

                                    wPill =
                                        case wState of
                                            "completed" ->
                                                "pill pill-ok"

                                            "succeeded" ->
                                                "pill pill-ok"

                                            "failed" ->
                                                "pill pill-err"

                                            "aborted" ->
                                                "pill pill-warn"

                                            "running" ->
                                                "pill pill-accent"

                                            _ ->
                                                "pill pill-info"

                                    versionText =
                                        case ( w.fromVersion, w.toVersion ) of
                                            ( Just f, Just t ) ->
                                                f ++ " → " ++ t

                                            ( Just f, Nothing ) ->
                                                f

                                            ( Nothing, Just t ) ->
                                                "→ " ++ t

                                            _ ->
                                                "—"
                                in
                                tr []
                                    [ td [ class "mono" ] [ text w.wireId ]
                                    , td [ class "mono" ] [ text (String.fromInt w.wave) ]
                                    , td [] [ span [ class wPill ] [ text w.state ] ]
                                    , td [ class "mono muted" ] [ text versionText ]
                                    , td [ class "mono" ]
                                        [ case w.error of
                                            Just e ->
                                                span [ class "cell-err" ] [ text e ]

                                            Nothing ->
                                                span [ class "muted" ] [ text "—" ]
                                        ]
                                    ]
                            )
                            run.wires
                        )
                    ]
                ]
        ]



-- TAB 5: HEALTH & ALERTS


viewHealthTab : Model -> Html Msg
viewHealthTab model =
    let
        isBusy =
            model.inFlight > 0

        hasUnacked =
            case model.alerts of
                Loaded items ->
                    List.any (not << .acked) items

                _ ->
                    False
    in
    div []
        [ section [ class "section", attribute "aria-label" "Alerts" ]
            [ div [ class "section-head" ]
                [ h2 [ class "section-title" ] [ text "Alerts" ]
                , div [ class "head-actions" ]
                    [ viewToggle model.showAckedAlerts "Show acknowledged" ToggleShowAckedAlerts isBusy
                    , if hasUnacked then
                        button [ type_ "button", class "subtle-btn", disabled isBusy, onClick AckAllAlerts ]
                            [ text "Ack all" ]

                      else
                        text ""
                    , button [ type_ "button", class "text-link", disabled isBusy, onClick RefreshHealth ]
                        [ text "Refresh" ]
                    ]
                ]
            , case model.alerts of
                NotAsked ->
                    div [ class "empty-line" ] [ text "Loading alerts…" ]

                Loading ->
                    div [ class "empty-line" ] [ text "Loading alerts…" ]

                Failed err ->
                    div [ class "empty-line" ] [ text err ]

                Loaded [] ->
                    div [ class "empty-line" ]
                        [ text
                            (if model.showAckedAlerts then
                                "No alerts recorded."

                             else
                                "No active alerts."
                            )
                        ]

                Loaded items ->
                    div [ class "table-wrap" ]
                        [ table [ class "data-table" ]
                            [ thead []
                                [ tr []
                                    [ th [] [ text "Severity" ]
                                    , th [] [ text "WIRE" ]
                                    , th [] [ text "Kind" ]
                                    , th [] [ text "Message" ]
                                    , th [] [ text "Time" ]
                                    , th [] [ text "" ]
                                    ]
                                ]
                            , tbody []
                                (List.map
                                    (\a ->
                                        let
                                            sevClass =
                                                case String.toLower a.severity of
                                                    "critical" ->
                                                        "pill pill-err"

                                                    "error" ->
                                                        "pill pill-err"

                                                    "warning" ->
                                                        "pill pill-warn"

                                                    _ ->
                                                        "pill pill-info"
                                        in
                                        tr []
                                            [ td [] [ span [ class sevClass ] [ text a.severity ] ]
                                            , td [ class "mono" ] [ text a.wireId ]
                                            , td [ class "mono muted" ] [ text a.kind ]
                                            , td [] [ text a.message ]
                                            , td [ class "mono muted" ] [ text (shortTimestamp a.at) ]
                                            , td [ class "actions-cell" ]
                                                [ if a.acked then
                                                    span [ class "muted mono" ] [ text "acked" ]

                                                  else
                                                    button
                                                        [ type_ "button"
                                                        , class "text-link"
                                                        , disabled isBusy
                                                        , onClick (AckAlert a.id)
                                                        ]
                                                        [ text "Ack" ]
                                                ]
                                            ]
                                    )
                                    items
                                )
                            ]
                        ]
            ]
        , section [ class "section", attribute "aria-label" "Fleet telemetry" ]
            [ div [ class "section-head" ]
                [ h2 [ class "section-title" ] [ text "Fleet Telemetry" ]
                , div [ class "head-actions" ]
                    [ a [ class "auth-link mono", href "/metrics", target "_blank", rel "noopener noreferrer" ]
                        [ text "Prometheus /metrics" ]
                    , button [ type_ "button", class "subtle-btn", disabled isBusy, onClick CollectTelemetry ]
                        [ text "Collect now" ]
                    ]
                ]
            , case model.telemetry of
                NotAsked ->
                    div [ class "empty-line" ] [ text "Loading telemetry…" ]

                Loading ->
                    div [ class "empty-line" ] [ text "Loading telemetry…" ]

                Failed err ->
                    div [ class "empty-line" ] [ text err ]

                Loaded payload ->
                    if List.isEmpty payload.snapshots then
                        div [ class "empty-line" ] [ text "No telemetry snapshots collected yet." ]

                    else
                        div [ class "table-wrap" ]
                            [ table [ class "data-table" ]
                                [ thead []
                                    [ tr []
                                        [ th [] [ text "WIRE" ]
                                        , th [] [ text "Memory" ]
                                        , th [] [ text "OOM" ]
                                        , th [] [ text "Uplink / PHY" ]
                                        , th [] [ text "RSTP TCs" ]
                                        , th [] [ text "Drift" ]
                                        , th [] [ text "Rollbacks" ]
                                        , th [] [ text "Firmware" ]
                                        ]
                                    ]
                                , tbody []
                                    (List.map viewTelemetryRow payload.snapshots)
                                ]
                            ]
            ]
        ]


viewTelemetryRow : WireTelemetrySnapshot -> Html Msg
viewTelemetryRow s =
    let
        memText =
            case ( s.memAvailableKb, s.memTotalKb ) of
                ( Just avail, Just tot ) ->
                    formatMemKb avail ++ " / " ++ formatMemKb tot

                ( Just avail, Nothing ) ->
                    formatMemKb avail ++ " free"

                _ ->
                    "—"

        uplinkParts =
            List.filterMap identity
                [ s.uplinkState
                , s.hopCount |> Maybe.map (\h -> String.fromInt h ++ "h")
                , s.backhaulPhyRateMbps |> Maybe.map (\r -> String.fromInt r ++ " Mbps")
                ]

        uplinkText =
            if List.isEmpty uplinkParts then
                "—"

            else
                String.join " · " uplinkParts

        driftCell =
            if s.configDrifted then
                div []
                    [ span [ class "pill pill-warn" ] [ text "drifted" ]
                    , if List.isEmpty s.driftedFiles then
                        text ""

                      else
                        div [ class "cell-note mono" ] [ text (String.join ", " s.driftedFiles) ]
                    ]

            else
                case ( s.configGeneration, s.expectedGeneration ) of
                    ( Just actual, Just expected ) ->
                        span [ class "mono muted" ] [ text ("g" ++ String.fromInt actual ++ "/g" ++ String.fromInt expected) ]

                    _ ->
                        span [ class "muted" ] [ text "clean" ]
    in
    tr []
        [ td [ class "mono" ]
            [ text s.wireId
            , div [ class "cell-note" ]
                [ text
                    (if s.connected then
                        "online"

                     else
                        "offline"
                    )
                ]
            ]
        , td [ class "mono" ] [ text memText ]
        , td [ class "mono" ]
            [ if s.oomKillCount > 0 then
                span [ class "pill pill-err" ] [ text (String.fromInt s.oomKillCount) ]

              else
                text "0"
            ]
        , td [ class "mono" ] [ text uplinkText ]
        , td [ class "mono" ] [ text (String.fromInt s.rstpTcCount) ]
        , td [] [ driftCell ]
        , td [ class "mono" ]
            [ text (String.fromInt s.rollbackCount)
            , case s.lastRollbackReason of
                Just r ->
                    div [ class "cell-note" ] [ text r ]

                Nothing ->
                    text ""
            ]
        , td [ class "mono muted" ] [ text (Maybe.withDefault "—" s.firmwareVersion) ]
        ]



-- TAB 6: CLUSTER


viewClusterTab : Model -> Html Msg
viewClusterTab model =
    let
        isBusy =
            model.inFlight > 0
    in
    div []
        [ section [ class "section", attribute "aria-label" "HA Cluster" ]
            [ div [ class "section-head" ]
                [ h2 [ class "section-title" ] [ text "HA Cluster & Auto-HA" ]
                , button [ type_ "button", class "text-link", disabled isBusy, onClick RefreshCluster ]
                    [ text "Refresh" ]
                ]
            , case model.cluster of
                NotAsked ->
                    div [ class "empty-line" ] [ text "Loading cluster status…" ]

                Loading ->
                    div [ class "empty-line" ] [ text "Loading cluster status…" ]

                Failed err ->
                    div [ class "empty-line" ] [ text err ]

                Loaded c ->
                    div []
                        [ detailStatic "Mode"
                            (if c.clustered then
                                "clustered"

                             else
                                "single-node"
                            )
                            "mono"
                        , detailStatic "Role" (normalizeClusterRole c) "mono"
                        , detailStatic "Node ID" (c.nodeId |> Maybe.map String.fromInt |> Maybe.withDefault "—") "mono"
                        , detailStatic "Leader"
                            (case c.leaderId of
                                Just lid ->
                                    String.fromInt lid
                                        ++ (case c.leaderHttpAddr of
                                                Just addr ->
                                                    " (" ++ addr ++ ")"

                                                Nothing ->
                                                    ""
                                           )

                                Nothing ->
                                    "—"
                            )
                            "mono"
                        , detailStatic "Current Term" (String.fromInt c.currentTerm) "mono"
                        , detailStatic "Last Applied" (c.lastApplied |> Maybe.map String.fromInt |> Maybe.withDefault "—") "mono"
                        , h3 [ class "subsection-title" ] [ span [] [ text "Auto-HA" ] ]
                        , detailStatic "Approved WIREs" (String.fromInt c.autoHa.approvedWires) "mono"
                        , detailStatic "Target Voters"
                            (String.fromInt c.autoHa.targetVoters ++ " (max " ++ String.fromInt c.autoHa.maxVoters ++ "; scales 3 / 5 / 7)")
                            "mono"
                        , detailStatic "Voters" (formatIntList c.voters) "mono"
                        , detailStatic "Learners" (formatIntList c.learners) "mono"
                        , detailStatic "Caught-up Learners" (formatIntList c.autoHa.caughtUpLearners) "mono"
                        , viewClusterMembers c model
                        , viewManualClusterControls model
                        ]
            ]
        ]


viewClusterMembers : ClusterStatus -> Model -> Html Msg
viewClusterMembers c model =
    let
        isBusy =
            model.inFlight > 0

        voterSet =
            Set.fromList c.voters

        learnerSet =
            Set.fromList c.learners

        nodeIdsFromMeta =
            Dict.keys c.nodes |> List.filterMap String.toInt

        allIds =
            (nodeIdsFromMeta ++ c.voters ++ c.learners)
                |> Set.fromList
                |> Set.toList
    in
    div []
        [ h3 [ class "subsection-title" ] [ span [] [ text "Members" ] ]
        , if List.isEmpty allIds then
            div [ class "empty-line" ] [ text "No Raft cluster members configured (standalone mode)." ]

          else
            div [ class "table-wrap" ]
                [ table [ class "data-table" ]
                    [ thead []
                        [ tr []
                            [ th [] [ text "Node" ]
                            , th [] [ text "Role" ]
                            , th [] [ text "Mgmt Endpoint" ]
                            , th [] [ text "Raft Addr" ]
                            , th [] [ text "HTTP Addr" ]
                            , th [] [ text "Pubkey" ]
                            , th [] [ text "" ]
                            ]
                        ]
                    , tbody []
                        (List.map
                            (\nid ->
                                let
                                    meta =
                                        Dict.get (String.fromInt nid) c.nodes

                                    isLeaderNode =
                                        c.leaderId == Just nid

                                    roleText =
                                        if isLeaderNode then
                                            "leader"

                                        else if Set.member nid voterSet then
                                            "voter"

                                        else if Set.member nid learnerSet then
                                            "learner"

                                        else
                                            "member"

                                    roleClass =
                                        case roleText of
                                            "leader" ->
                                                "pill pill-ok"

                                            "voter" ->
                                                "pill pill-accent"

                                            _ ->
                                                "pill pill-info"

                                    confirmingThis =
                                        case model.confirmRemoveMember of
                                            Just cr ->
                                                if cr.nodeId == nid then
                                                    Just cr

                                                else
                                                    Nothing

                                            Nothing ->
                                                Nothing

                                    knownHeadId =
                                        meta |> Maybe.andThen .headId
                                in
                                tr []
                                    [ td [ class "mono" ] [ text (String.fromInt nid) ]
                                    , td [] [ span [ class roleClass ] [ text roleText ] ]
                                    , td [ class "mono muted" ]
                                        [ text (meta |> Maybe.map .mgmtEndpoint |> Maybe.map nonEmptyOrDash |> Maybe.withDefault "—") ]
                                    , td [ class "mono muted" ]
                                        [ text (meta |> Maybe.map .raftAddr |> Maybe.map nonEmptyOrDash |> Maybe.withDefault "—") ]
                                    , td [ class "mono muted" ]
                                        [ text (meta |> Maybe.map .httpAddr |> Maybe.map nonEmptyOrDash |> Maybe.withDefault "—") ]
                                    , td [ class "mono muted", title (meta |> Maybe.map .pubkeyHex |> Maybe.withDefault "") ]
                                        [ text (meta |> Maybe.map (.pubkeyHex >> truncateStr 14) |> Maybe.withDefault "—") ]
                                    , td [ class "actions-cell" ]
                                        [ if isLeaderNode then
                                            if c.isLeader && c.clustered && List.length c.voters > 1 then
                                                button
                                                    [ type_ "button"
                                                    , class "subtle-btn"
                                                    , disabled isBusy
                                                    , onClick StepDownLeader
                                                    ]
                                                    [ text "Step down" ]

                                            else
                                                text ""

                                          else
                                            case confirmingThis of
                                                Just cr ->
                                                    div [ class "confirm-group" ]
                                                        [ case knownHeadId of
                                                            Just _ ->
                                                                text ""

                                                            Nothing ->
                                                                input
                                                                    [ type_ "text"
                                                                    , class "compact-input"
                                                                    , placeholder "head_id hex"
                                                                    , value cr.headId
                                                                    , onInput UpdateRemoveHeadId
                                                                    ]
                                                                    []
                                                        , span [ class "confirm-label" ] [ text "Confirm remove?" ]
                                                        , button
                                                            [ type_ "button"
                                                            , class "danger-btn"
                                                            , disabled isBusy
                                                            , onClick ConfirmRemoveMember
                                                            ]
                                                            [ text "Remove" ]
                                                        , button
                                                            [ type_ "button"
                                                            , class "text-link"
                                                            , onClick CancelRemoveMember
                                                            ]
                                                            [ text "Cancel" ]
                                                        ]

                                                Nothing ->
                                                    button
                                                        [ type_ "button"
                                                        , class "text-link danger"
                                                        , disabled isBusy
                                                        , onClick (AskRemoveMember nid knownHeadId)
                                                        ]
                                                        [ text "Remove" ]
                                        ]
                                    ]
                            )
                            allIds
                        )
                    ]
                ]
        ]


viewManualClusterControls : Model -> Html Msg
viewManualClusterControls model =
    let
        af =
            model.addMemberForm

        isBusy =
            model.inFlight > 0
    in
    details [ class "disclosure" ]
        [ summary [] [ text "Manual Cluster Controls (external non-OpenWrt HEADs)" ]
        , div [ class "disclosure-body" ]
            [ p [ class "section-note" ]
                [ text "OpenWrt WIREs are enrolled automatically via auto-HA. Use these controls only when managing external non-OpenWrt HEAD peers." ]
            , h3 [ class "subsection-title" ] [ span [] [ text "Add Member" ] ]
            , form [ class "form-grid", onSubmit SubmitAddMember, attribute "autocomplete" "off" ]
                [ detailInputMono "cl-node-id" "Node ID" af.nodeId "e.g. 2" UpdateAddNodeId True Nothing Nothing "number"
                , detailInputMono "cl-pubkey" "Pubkey (hex)" af.pubkey "X25519 public key hex" UpdateAddPubkey True Nothing Nothing "text"
                , detailInputMono "cl-mgmt" "Mgmt Endpoint" af.mgmtEndpoint "host:port" UpdateAddMgmtEndpoint True Nothing Nothing "text"
                , detailInputMono "cl-raft" "Raft Addr" af.raftAddr "host:port" UpdateAddRaftAddr True Nothing Nothing "text"
                , detailInputMono "cl-http" "HTTP Addr" af.httpAddr "http://host:port" UpdateAddHttpAddr True Nothing Nothing "text"
                , div [ class "form-actions" ]
                    [ span [ class "row-sub" ] [ text "Adds member as a learner and updates heads.signed." ]
                    , button [ type_ "submit", class "action-btn", disabled isBusy ] [ text "Add member" ]
                    ]
                ]
            , h3 [ class "subsection-title" ] [ span [] [ text "Promote Voters" ] ]
            , form [ class "form-grid", onSubmit SubmitPromoteVoters, attribute "autocomplete" "off" ]
                [ detailInputMono "cl-voters" "Voter Node IDs" model.promoteVoterIds "e.g. 1, 2, 3" UpdatePromoteVoterIds True Nothing Nothing "text"
                , div [ class "form-actions" ]
                    [ span [ class "row-sub" ] [ text "Comma-separated Raft voter node IDs (must form an odd quorum)." ]
                    , button [ type_ "submit", class "action-btn", disabled isBusy ] [ text "Promote voters" ]
                    ]
                ]
            ]
        ]



-- SHARED VIEW HELPERS


detailStatic : String -> String -> String -> Html msg
detailStatic keyText valText valClass =
    div [ class "detail-row" ]
        [ span [ class "detail-key" ] [ text keyText ]
        , span [ class ("detail-val " ++ valClass) ] [ text valText ]
        ]


detailInput :
    String
    -> String
    -> String
    -> String
    -> (String -> msg)
    -> Bool
    -> Maybe Int
    -> Maybe Int
    -> String
    -> Html msg
detailInput inputId labelText val placeholderText onChange isReq maybeMinLen maybeMaxLen inputType =
    detailInputHelper "line-input" inputId labelText val placeholderText onChange isReq maybeMinLen maybeMaxLen inputType


detailInputMono :
    String
    -> String
    -> String
    -> String
    -> (String -> msg)
    -> Bool
    -> Maybe Int
    -> Maybe Int
    -> String
    -> Html msg
detailInputMono inputId labelText val placeholderText onChange isReq maybeMinLen maybeMaxLen inputType =
    detailInputHelper "line-input mono" inputId labelText val placeholderText onChange isReq maybeMinLen maybeMaxLen inputType


detailInputHelper :
    String
    -> String
    -> String
    -> String
    -> String
    -> (String -> msg)
    -> Bool
    -> Maybe Int
    -> Maybe Int
    -> String
    -> Html msg
detailInputHelper cls inputId labelText val placeholderText onChange isReq maybeMinLen maybeMaxLen inputType =
    let
        minAttrs =
            case maybeMinLen of
                Just n ->
                    [ minlength n ]

                Nothing ->
                    []

        maxAttrs =
            case maybeMaxLen of
                Just n ->
                    [ maxlength n ]

                Nothing ->
                    []
    in
    div [ class "detail-row" ]
        [ label [ class "detail-key", for inputId ] [ text labelText ]
        , input
            ([ id inputId
             , class cls
             , type_ inputType
             , value val
             , placeholder placeholderText
             , onInput onChange
             , required isReq
             ]
                ++ minAttrs
                ++ maxAttrs
            )
            []
        ]


detailSelect : String -> String -> String -> (String -> msg) -> List ( String, String ) -> Html msg
detailSelect selectId labelText currentVal onChange options =
    div [ class "detail-row" ]
        [ label [ class "detail-key", for selectId ] [ text labelText ]
        , select
            [ id selectId
            , class "line-select mono"
            , value currentVal
            , onInput onChange
            ]
            (List.map
                (\( v, lbl ) ->
                    option [ value v, selected (v == currentVal) ] [ text lbl ]
                )
                options
            )
        ]


viewToggle : Bool -> String -> msg -> Bool -> Html msg
viewToggle isActive labelText onPress isDisabled =
    button
        [ type_ "button"
        , classList [ ( "toggle", True ), ( "active", isActive ) ]
        , attribute "aria-pressed"
            (if isActive then
                "true"

             else
                "false"
            )
        , disabled isDisabled
        , onClick onPress
        ]
        [ span [ class "toggle-mark" ]
            [ text
                (if isActive then
                    "[x]"

                 else
                    "[ ]"
                )
            ]
        , span [] [ text labelText ]
        ]



-- HTTP REQUESTS


expectJsonWithError : (Result ApiError a -> msg) -> Decoder a -> Http.Expect msg
expectJsonWithError toMsg decoder =
    Http.expectStringResponse toMsg <|
        \response ->
            case response of
                Http.BadUrl_ url ->
                    Err (BadUrlError url)

                Http.Timeout_ ->
                    Err TimeoutError

                Http.NetworkError_ ->
                    Err (NetworkError "Network error — check connection to HEAD controller.")

                Http.BadStatus_ metadata body ->
                    let
                        extracted =
                            Decode.decodeString (Decode.field "error" Decode.string) body
                                |> Result.toMaybe
                                |> Maybe.andThen
                                    (\s ->
                                        if String.isEmpty (String.trim s) then
                                            Nothing

                                        else
                                            Just (String.trim s)
                                    )
                                |> Maybe.withDefault
                                    (if String.isEmpty (String.trim body) then
                                        metadata.statusText

                                     else
                                        String.trim body
                                    )
                    in
                    Err (HttpError metadata.statusCode extracted)

                Http.GoodStatus_ _ body ->
                    case Decode.decodeString decoder body of
                        Ok val ->
                            Ok val

                        Err err ->
                            Err (DecodeError (Decode.errorToString err))


formatApiError : String -> ApiError -> String
formatApiError action err =
    case err of
        HttpError 503 msg ->
            "Service unavailable (503) — " ++ msg

        HttpError code msg ->
            if String.isEmpty msg then
                action ++ " failed (HTTP " ++ String.fromInt code ++ ")"

            else
                msg

        NetworkError msg ->
            msg

        TimeoutError ->
            action ++ " timed out"

        DecodeError msg ->
            action ++ " returned unexpected JSON: " ++ msg

        BadUrlError url ->
            "Invalid URL: " ++ url


fetchStatus : SyncMode -> Cmd Msg
fetchStatus syncMode =
    Http.get
        { url = "/api/status"
        , expect = expectJsonWithError (GotStatus syncMode) statusDecoder
        }


fetchIntentHistory : Cmd Msg
fetchIntentHistory =
    Http.get
        { url = "/api/intent/history"
        , expect = expectJsonWithError GotIntentHistory intentHistoryDecoder
        }


fetchTailscale : String -> Cmd Msg
fetchTailscale wireId =
    let
        qs =
            if String.isEmpty wireId then
                ""

            else
                "?wire=" ++ Url.percentEncode wireId
    in
    Http.get
        { url = "/api/tailscale" ++ qs
        , expect = expectJsonWithError GotTailscale tailscaleLiveDecoder
        }


fetchFabric : Cmd Msg
fetchFabric =
    Http.get
        { url = "/api/fabric"
        , expect = expectJsonWithError GotFabric fabricStatusDecoder
        }


fetchBackhaul : Cmd Msg
fetchBackhaul =
    Http.get
        { url = "/api/backhaul"
        , expect = expectJsonWithError GotBackhaul backhaulStatusDecoder
        }


fetchRf : Cmd Msg
fetchRf =
    Http.get
        { url = "/api/rf"
        , expect = expectJsonWithError GotRf rfStatusDecoder
        }


fetchUpgrades : (Result ApiError (List UpgradeRun) -> Msg) -> Cmd Msg
fetchUpgrades tagger =
    Http.get
        { url = "/api/upgrades"
        , expect = expectJsonWithError tagger (Decode.field "runs" (Decode.list upgradeRunDecoder))
        }


fetchAlerts : Bool -> Cmd Msg
fetchAlerts includeAll =
    let
        qs =
            if includeAll then
                "?all=true"

            else
                ""
    in
    Http.get
        { url = "/api/alerts" ++ qs
        , expect = expectJsonWithError (GotAlerts includeAll) (Decode.field "alerts" (Decode.list alertDecoder))
        }


fetchTelemetry : Bool -> Cmd Msg
fetchTelemetry collect =
    let
        qs =
            if collect then
                "?collect=true"

            else
                ""
    in
    Http.get
        { url = "/api/telemetry" ++ qs
        , expect = expectJsonWithError GotTelemetry telemetryPayloadDecoder
        }


fetchCluster : Cmd Msg
fetchCluster =
    Http.get
        { url = "/api/cluster"
        , expect = expectJsonWithError GotCluster clusterStatusDecoder
        }


fetchNetworks : Cmd Msg
fetchNetworks =
    Http.get
        { url = "/api/networks"
        , expect = expectJsonWithError GotNetworks networksSnapshotDecoder
        }


submitSaveNetwork : NetworkForm -> Cmd Msg
submitSaveNetwork f =
    let
        kind =
            normalizeNetworkKind f.kind

        isPsk =
            isPskSecurity f.security

        isEnt =
            isEnterpriseSecurity f.security

        radiusPortVal =
            if isEnt then
                String.trim f.radiusPort
                    |> String.toInt
                    |> Maybe.withDefault 1812
                    |> Encode.int

            else
                Encode.null

        body =
            Encode.object
                [ ( "original_name", f.originalName |> Maybe.map Encode.string |> Maybe.withDefault Encode.null )
                , ( "name", Encode.string (String.trim f.name) )
                , ( "kind", Encode.string kind )
                , ( "internet", Encode.bool f.internet )
                , ( "mdns_reflect"
                  , Encode.bool
                        (if kind == "guest" then
                            False

                         else
                            f.mdnsReflect
                        )
                  )
                , ( "allow_from_main", Encode.bool f.allowFromMain )
                , ( "security", Encode.string f.security )
                , ( "passphrase"
                  , if isPsk then
                        encodeNullableRaw f.passphrase

                    else
                        Encode.null
                  )
                , ( "radius_server"
                  , if isEnt then
                        encodeNullableTrimmed f.radiusServer

                    else
                        Encode.null
                  )
                , ( "radius_port", radiusPortVal )
                , ( "radius_secret"
                  , if isEnt then
                        encodeNullableRaw f.radiusSecret

                    else
                        Encode.null
                  )
                , ( "txpower", Encode.string f.txpower )
                , ( "txpower_dbm", String.trim f.txpowerDbm |> String.toInt |> Maybe.map Encode.int |> Maybe.withDefault Encode.null )
                , ( "vlan", String.trim f.vlan |> String.toInt |> Maybe.map Encode.int |> Maybe.withDefault Encode.null )
                , ( "bands", Encode.list Encode.string f.bands )
                , ( "isolate", Encode.bool f.isolate )
                ]

        decoder =
            Decode.map2 Tuple.pair
                (Decode.field "generation" Decode.int)
                (defaultField "name" (String.trim f.name) Decode.string)
    in
    Http.post
        { url = "/api/networks"
        , body = Http.jsonBody body
        , expect = expectJsonWithError GotSaveNetworkResult decoder
        }


submitDeleteNetwork : String -> Cmd Msg
submitDeleteNetwork netName =
    Http.post
        { url = "/api/networks/delete"
        , body = Http.jsonBody (Encode.object [ ( "name", Encode.string netName ) ])
        , expect = expectJsonWithError (GotDeleteNetworkResult netName) (Decode.field "generation" Decode.int)
        }


submitAssignNetworkPort : String -> String -> Maybe String -> Cmd Msg
submitAssignNetworkPort wireId portName maybeNet =
    let
        body =
            Encode.object
                [ ( "wire_id", Encode.string wireId )
                , ( "port", Encode.string portName )
                , ( "network", maybeNet |> Maybe.map Encode.string |> Maybe.withDefault Encode.null )
                ]
    in
    Http.post
        { url = "/api/networks/ports"
        , body = Http.jsonBody body
        , expect = expectJsonWithError (GotAssignPortResult wireId portName maybeNet) (Decode.field "generation" Decode.int)
        }


submitSetup : SetupForm -> Cmd Msg
submitSetup sf =
    let
        body =
            Encode.object
                [ ( "router_name", encodeNullableTrimmed sf.routerName )
                , ( "site_name", encodeNullableTrimmed sf.siteName )
                , ( "country", encodeNullableTrimmed sf.country )
                , ( "lan_cidr", encodeNullableTrimmed sf.lanCidr )
                , ( "wan_port", encodeNullableTrimmed sf.wanPort )
                , ( "ap_ssid", Encode.string (String.trim sf.apSsid) )
                , ( "ap_passphrase", Encode.string sf.apPassphrase )
                , ( "ap_security", Encode.string sf.apSecurity )
                , ( "cellular_device", encodeNullableTrimmed sf.cellularDevice )
                , ( "cellular_apn", encodeNullableTrimmed sf.cellularApn )
                , ( "tailscale_enabled", Encode.bool sf.tsEnabled )
                , ( "tailscale_auth_key"
                  , if sf.tsEnabled then
                        encodeNullableTrimmed sf.tsAuthKey

                    else
                        Encode.null
                  )
                , ( "tailscale_exit_node", Encode.bool (sf.tsEnabled && sf.tsExitNode) )
                , ( "tailscale_accept_routes"
                  , if sf.tsEnabled then
                        Encode.bool sf.tsAcceptRoutes

                    else
                        Encode.null
                  )
                , ( "tailscale_ssh", Encode.bool (sf.tsEnabled && sf.tsSsh) )
                , ( "tailscale_domain"
                  , if sf.tsEnabled then
                        encodeNullableTrimmed sf.tsDomain

                    else
                        Encode.null
                  )
                ]
    in
    Http.post
        { url = "/api/setup"
        , body = Http.jsonBody body
        , expect = expectJsonWithError GotSetupResult (Decode.field "generation" Decode.int)
        }


submitRollback : Int -> Cmd Msg
submitRollback gen =
    Http.post
        { url = "/api/intent/rollback"
        , body = Http.jsonBody (Encode.object [ ( "generation", Encode.int gen ) ])
        , expect = expectJsonWithError (GotRollbackResult gen) generationResponseDecoder
        }


scanWifi : String -> Cmd Msg
scanWifi wireId =
    let
        qs =
            if String.isEmpty wireId then
                ""

            else
                "?wire=" ++ Url.percentEncode wireId
    in
    Http.get
        { url = "/api/wifi/scan" ++ qs
        , expect = expectJsonWithError GotWifiScan (defaultField "networks" [] (Decode.list wifiNetworkDecoder))
        }


submitJoinWifi : String -> JoinForm -> Cmd Msg
submitJoinWifi wireId jf =
    let
        ssid =
            String.trim jf.ssid

        body =
            Encode.object
                [ ( "wire_id", encodeNullableTrimmed wireId )
                , ( "device", Encode.string jf.band )
                , ( "ssid", Encode.string ssid )
                , ( "bssid", encodeNullableTrimmed jf.bssid )
                , ( "security", Encode.string jf.security )
                , ( "passphrase"
                  , if jf.security == "none" then
                        Encode.null

                    else
                        Encode.string jf.passphrase
                  )
                , ( "untrusted", Encode.bool jf.untrusted )
                , ( "captive_portal", Encode.bool jf.captivePortal )
                ]
    in
    Http.post
        { url = "/api/wifi/join"
        , body = Http.jsonBody body
        , expect = expectJsonWithError (GotJoinResult ssid) (Decode.field "generation" Decode.int)
        }


submitCaptivePortal : String -> String -> Bool -> Cmd Msg
submitCaptivePortal wireId name enabled =
    let
        body =
            Encode.object
                [ ( "wire_id", encodeNullableTrimmed wireId )
                , ( "name", Encode.string name )
                , ( "enabled", Encode.bool enabled )
                ]
    in
    Http.post
        { url = "/api/wifi/captive-portal"
        , body = Http.jsonBody body
        , expect = expectJsonWithError (GotCaptivePortalResult enabled) (Decode.field "generation" Decode.int)
        }


submitTailscale : TailscaleForm -> Cmd Msg
submitTailscale tf =
    let
        body =
            Encode.object
                [ ( "enabled", Encode.bool tf.enabled )
                , ( "auth_key"
                  , if tf.enabled && not tf.clearKey then
                        encodeNullableTrimmed tf.authKey

                    else
                        Encode.null
                  )
                , ( "clear_auth_key", Encode.bool (tf.enabled && tf.clearKey) )
                , ( "advertise_exit_node", Encode.bool (tf.enabled && tf.exitNode) )
                , ( "accept_routes"
                  , if tf.enabled then
                        Encode.bool tf.acceptRoutes

                    else
                        Encode.bool True
                  )
                , ( "ssh", Encode.bool (tf.enabled && tf.ssh) )
                , ( "tailnet_domain"
                  , if tf.enabled then
                        encodeNullableTrimmed tf.domain

                    else
                        Encode.null
                  )
                ]
    in
    Http.post
        { url = "/api/tailscale"
        , body = Http.jsonBody body
        , expect = expectJsonWithError (GotTailscaleUpdateResult tf.enabled) (Decode.field "generation" Decode.int)
        }


submitCellular : String -> CellularForm -> Cmd Msg
submitCellular wireId cf =
    let
        mtuVal =
            if cf.enabled then
                String.trim cf.mtu |> String.toInt |> Maybe.map Encode.int |> Maybe.withDefault Encode.null

            else
                Encode.null

        metricVal =
            if cf.enabled then
                String.trim cf.metric |> String.toInt |> Maybe.map Encode.int |> Maybe.withDefault Encode.null

            else
                Encode.null

        body =
            Encode.object
                [ ( "wire_id", encodeNullableTrimmed wireId )
                , ( "enabled", Encode.bool cf.enabled )
                , ( "device"
                  , if cf.enabled then
                        encodeNullableTrimmed cf.device

                    else
                        Encode.null
                  )
                , ( "apn"
                  , if cf.enabled then
                        encodeNullableTrimmed cf.apn

                    else
                        Encode.null
                  )
                , ( "mtu", mtuVal )
                , ( "metric", metricVal )
                ]
    in
    Http.post
        { url = "/api/uplinks/cellular"
        , body = Http.jsonBody body
        , expect = expectJsonWithError (GotCellularUpdateResult cf.enabled) (Decode.field "generation" Decode.int)
        }


submitWireAction : String -> String -> (Result ApiError (Maybe Int) -> Msg) -> Cmd Msg
submitWireAction url wireId tagger =
    Http.post
        { url = url
        , body = Http.jsonBody (Encode.object [ ( "wire_id", Encode.string wireId ) ])
        , expect = expectJsonWithError tagger (optionalField "wires_version" Decode.int)
        }


submitArmPort : ArmPortForm -> Cmd Msg
submitArmPort af =
    let
        portText =
            String.trim af.portName

        durationVal =
            String.trim af.durationS |> String.toInt |> Maybe.map Encode.int |> Maybe.withDefault Encode.null

        body =
            Encode.object
                [ ( "wire_id", Encode.string af.wireId )
                , ( "port", Encode.string portText )
                , ( "duration_s", durationVal )
                ]
    in
    Http.post
        { url = "/api/fabric/arm-port"
        , body = Http.jsonBody body
        , expect = expectJsonWithError (GotArmPortResult af.wireId portText) (Decode.succeed "ok")
        }


submitMeshing : Bool -> Cmd Msg
submitMeshing enabled =
    Http.post
        { url = "/api/fabric/meshing"
        , body = Http.jsonBody (Encode.object [ ( "enabled", Encode.bool enabled ) ])
        , expect = expectJsonWithError (GotMeshingResult enabled) (Decode.field "generation" Decode.int)
        }


submitRfReplan : Bool -> Cmd Msg
submitRfReplan force =
    Http.post
        { url = "/api/rf/replan"
        , body = Http.jsonBody (Encode.object [ ( "force", Encode.bool force ) ])
        , expect = expectJsonWithError (GotRfReplanResult force) (Decode.field "plan" rfPlanDecoder)
        }


submitStartUpgrade : UpgradeForm -> Cmd Msg
submitStartUpgrade uf =
    let
        pkgs =
            uf.packages
                |> String.split ","
                |> List.map String.trim
                |> List.filter (not << String.isEmpty)

        body =
            Encode.object
                [ ( "target_release", Encode.string (String.trim uf.targetRelease) )
                , ( "asu_url", encodeNullableTrimmed uf.asuUrl )
                , ( "packages", Encode.list Encode.string pkgs )
                ]
    in
    Http.post
        { url = "/api/upgrades/start"
        , body = Http.jsonBody body
        , expect = expectJsonWithError GotStartUpgradeResult upgradeRunDecoder
        }


submitAbortUpgrade : String -> Cmd Msg
submitAbortUpgrade runId =
    Http.post
        { url = "/api/upgrades/abort"
        , body = Http.jsonBody (Encode.object [ ( "run_id", Encode.string runId ) ])
        , expect = expectJsonWithError (GotAbortUpgradeResult runId) (defaultField "aborted" True Decode.bool)
        }


submitAckAlert : Maybe Int -> Bool -> Cmd Msg
submitAckAlert maybeId ackAll =
    let
        fields =
            case maybeId of
                Just aid ->
                    [ ( "id", Encode.int aid ), ( "all", Encode.bool False ) ]

                Nothing ->
                    [ ( "all", Encode.bool ackAll ) ]
    in
    Http.post
        { url = "/api/alerts/ack"
        , body = Http.jsonBody (Encode.object fields)
        , expect = expectJsonWithError GotAckAlertsResult (defaultField "acked" 0 Decode.int)
        }


submitStepDown : Cmd Msg
submitStepDown =
    Http.post
        { url = "/api/cluster/step-down"
        , body = Http.emptyBody
        , expect = expectJsonWithError GotStepDownResult (Decode.succeed ())
        }


submitRemoveMember : Int -> String -> Cmd Msg
submitRemoveMember nodeId headId =
    Http.post
        { url = "/api/cluster/remove-member"
        , body =
            Http.jsonBody
                (Encode.object
                    [ ( "node_id", Encode.int nodeId )
                    , ( "head_id", Encode.string headId )
                    ]
                )
        , expect = expectJsonWithError (GotRemoveMemberResult nodeId) clusterStatusDecoder
        }


submitAddMember : Int -> AddMemberForm -> Cmd Msg
submitAddMember nodeId af =
    Http.post
        { url = "/api/cluster/add-member"
        , body =
            Http.jsonBody
                (Encode.object
                    [ ( "node_id", Encode.int nodeId )
                    , ( "pubkey", Encode.string (String.trim af.pubkey) )
                    , ( "mgmt_endpoint", Encode.string (String.trim af.mgmtEndpoint) )
                    , ( "raft_addr", Encode.string (String.trim af.raftAddr) )
                    , ( "http_addr", Encode.string (String.trim af.httpAddr) )
                    ]
                )
        , expect = expectJsonWithError GotAddMemberResult clusterStatusDecoder
        }


submitPromoteVoters : List Int -> Cmd Msg
submitPromoteVoters voterIds =
    Http.post
        { url = "/api/cluster/promote-voters"
        , body = Http.jsonBody (Encode.object [ ( "voter_ids", Encode.list Encode.int voterIds ) ])
        , expect = expectJsonWithError GotPromoteVotersResult clusterStatusDecoder
        }



-- DECODERS


andMap : Decoder a -> Decoder (a -> b) -> Decoder b
andMap =
    Decode.map2 (|>)


optionalField : String -> Decoder a -> Decoder (Maybe a)
optionalField fieldName innerDecoder =
    Decode.field fieldName Decode.value
        |> Decode.maybe
        |> Decode.andThen
            (\mVal ->
                case mVal of
                    Nothing ->
                        Decode.succeed Nothing

                    Just val ->
                        case Decode.decodeValue (Decode.nullable innerDecoder) val of
                            Ok res ->
                                Decode.succeed res

                            Err err ->
                                Decode.fail ("field " ++ fieldName ++ ": " ++ Decode.errorToString err)
            )


defaultField : String -> a -> Decoder a -> Decoder a
defaultField fieldName fallback innerDecoder =
    optionalField fieldName innerDecoder
        |> Decode.map (Maybe.withDefault fallback)


statusDecoder : Decoder StatusSnapshot
statusDecoder =
    Decode.map4 StatusSnapshot
        (Decode.field "site_id" Decode.string)
        (optionalField "generation" Decode.int)
        (defaultField "connected_wires" [] (Decode.list Decode.string))
        (defaultField "sites" [] (Decode.list siteStatusDecoder))


siteStatusDecoder : Decoder SiteStatus
siteStatusDecoder =
    Decode.map6 SiteStatus
        (Decode.field "site_id" Decode.string)
        (defaultField "name" "" Decode.string)
        (optionalField "lan_cidr" Decode.string)
        (optionalField "ap_ssid" Decode.string)
        (optionalField "tailscale_config" tailscaleConfigDecoder)
        (defaultField "wires" [] (Decode.list wireStatusDecoder))


tailscaleConfigDecoder : Decoder TailscaleConfigSummary
tailscaleConfigDecoder =
    Decode.map7 TailscaleConfigSummary
        (defaultField "enabled" False Decode.bool)
        (defaultField "advertise_exit_node" False Decode.bool)
        (defaultField "accept_routes" True Decode.bool)
        (defaultField "ssh" False Decode.bool)
        (defaultField "has_auth_key" False Decode.bool)
        (defaultField "advertise_routes" [] (Decode.list Decode.string))
        (optionalField "tailnet_domain" Decode.string)


wireStatusDecoder : Decoder WireStatus
wireStatusDecoder =
    Decode.map7 WireStatus
        (Decode.field "wire_id" Decode.string)
        (defaultField "name" "" Decode.string)
        (defaultField "connected" False Decode.bool)
        (optionalField "board" Decode.string)
        (optionalField "wan_port" Decode.string)
        (defaultField "wifi_sta" [] (Decode.list wifiStaDecoder))
        (optionalField "cellular" cellularDecoder)


wifiStaDecoder : Decoder WifiStaStatus
wifiStaDecoder =
    Decode.map8 WifiStaStatus
        (Decode.field "name" Decode.string)
        (Decode.field "device" Decode.string)
        (Decode.field "ssid" Decode.string)
        (optionalField "bssid" Decode.string)
        (Decode.field "security" Decode.string)
        (defaultField "untrusted" False Decode.bool)
        (defaultField "captive_portal" False Decode.bool)
        (optionalField "metric" Decode.int)


cellularDecoder : Decoder CellularStatus
cellularDecoder =
    Decode.map5 CellularStatus
        (Decode.field "name" Decode.string)
        (Decode.field "device" Decode.string)
        (optionalField "apn" Decode.string)
        (optionalField "mtu" Decode.int)
        (optionalField "metric" Decode.int)


intentHistoryDecoder : Decoder (List IntentGeneration)
intentHistoryDecoder =
    Decode.oneOf
        [ Decode.field "generations" (Decode.list intentGenerationDecoder)
        , Decode.field "history" (Decode.list intentGenerationDecoder)
        , Decode.list intentGenerationDecoder
        ]


intentGenerationDecoder : Decoder IntentGeneration
intentGenerationDecoder =
    Decode.map4 IntentGeneration
        (Decode.oneOf
            [ Decode.field "generation" Decode.int
            , Decode.field "gen" Decode.int
            ]
        )
        (defaultField "created_at" "" Decode.string)
        (defaultField "author" "" Decode.string)
        (Decode.oneOf
            [ Decode.field "note" Decode.string
            , Decode.field "comment" Decode.string
            , Decode.succeed ""
            ]
        )


generationResponseDecoder : Decoder Int
generationResponseDecoder =
    Decode.oneOf
        [ Decode.field "generation" Decode.int
        , Decode.field "gen" Decode.int
        ]


wifiNetworkDecoder : Decoder WifiNetwork
wifiNetworkDecoder =
    Decode.map6 WifiNetwork
        (Decode.field "ssid" Decode.string)
        (optionalField "bssid" Decode.string)
        (defaultField "band" "5g" Decode.string)
        (defaultField "channel" 0 Decode.int)
        (defaultField "security" "none" Decode.string)
        (defaultField "signal_dbm" 0 Decode.int)


tailscaleLiveDecoder : Decoder TailscaleLive
tailscaleLiveDecoder =
    Decode.map4 TailscaleLive
        (defaultField "backend_state" "Unknown" Decode.string)
        (optionalField "hostname" Decode.string)
        (defaultField "tailscale_ips" [] (Decode.list Decode.string))
        (optionalField "auth_url" Decode.string)


fabricStatusDecoder : Decoder FabricStatus
fabricStatusDecoder =
    Decode.map5 FabricStatus
        (optionalField "wires_version" Decode.int)
        (defaultField "pending" [] (Decode.list pendingWireDecoder))
        (defaultField "approved" [] (Decode.list approvedWireDecoder))
        (defaultField "wires" Dict.empty (Decode.dict wireFabricLiveDecoder))
        (defaultField "alerts" [] (Decode.list fabricAlertDecoder))


pendingWireDecoder : Decoder PendingWire
pendingWireDecoder =
    Decode.map7 PendingWire
        (Decode.field "wire_id" Decode.string)
        (defaultField "fingerprint" "" Decode.string)
        (defaultField "pubkey" "" Decode.string)
        (defaultField "first_seen" "" Decode.string)
        (defaultField "last_seen" "" Decode.string)
        (defaultField "reported_by" "" Decode.string)
        (defaultField "observed_port" "" Decode.string)


approvedWireDecoder : Decoder ApprovedWire
approvedWireDecoder =
    Decode.map4 ApprovedWire
        (Decode.field "wire_id" Decode.string)
        (defaultField "pubkey" "" Decode.string)
        (defaultField "approved_at" "" Decode.string)
        (defaultField "approved_by" "" Decode.string)


wireFabricLiveDecoder : Decoder WireFabricLive
wireFabricLiveDecoder =
    Decode.map6 WireFabricLive
        (optionalField "is_root" Decode.bool)
        (optionalField "uplink_state" Decode.string)
        (optionalField "path_cost" Decode.int)
        (optionalField "hop_count" Decode.int)
        (optionalField "parent_id" Decode.string)
        (optionalField "downstream_count" Decode.int)


fabricAlertDecoder : Decoder FabricAlert
fabricAlertDecoder =
    Decode.map3 FabricAlert
        (defaultField "at" "" Decode.string)
        (defaultField "wire_id" "" Decode.string)
        (defaultField "message" "" Decode.string)


backhaulStatusDecoder : Decoder BackhaulStatus
backhaulStatusDecoder =
    Decode.map4 BackhaulStatus
        (defaultField "dpp_csign" "" Decode.string)
        (defaultField "meshing" False Decode.bool)
        (defaultField "wires" Dict.empty (Decode.dict wireBackhaulLiveDecoder))
        (defaultField "dpp_relay_events" [] (Decode.list dppRelayEventDecoder))


wireBackhaulLiveDecoder : Decoder WireBackhaulLive
wireBackhaulLiveDecoder =
    let
        incumbentParent =
            Decode.maybe (Decode.field "incumbent_parent" (Decode.value))
                |> Decode.andThen
                    (\mv ->
                        case mv of
                            Nothing ->
                                Decode.succeed ( Nothing, Nothing )

                            Just v ->
                                let
                                    wid =
                                        Decode.decodeValue (optionalField "wire_id" Decode.string) v
                                            |> Result.withDefault Nothing

                                    rate =
                                        Decode.decodeValue (optionalField "phy_rate_mbps" Decode.int) v
                                            |> Result.withDefault Nothing
                                in
                                Decode.succeed ( wid, rate )
                    )
    in
    incumbentParent
        |> Decode.andThen
            (\( pWid, pRate ) ->
                Decode.succeed (WireBackhaulLive pWid)
                    |> andMap
                        (case pRate of
                            Just _ ->
                                Decode.succeed pRate

                            Nothing ->
                                optionalField "backhaul_phy_rate_mbps" Decode.int
                        )
                    |> andMap (optionalField "channel" Decode.int)
                    |> andMap (optionalField "freq_mhz" Decode.int)
                    |> andMap (optionalField "mode" Decode.string)
                    |> andMap
                        (Decode.oneOf
                            [ Decode.field "peers" (Decode.list Decode.value) |> Decode.map (List.length >> Just)
                            , Decode.field "peers_count" Decode.int |> Decode.map Just
                            , Decode.succeed Nothing
                            ]
                        )
            )


dppRelayEventDecoder : Decoder DppRelayEvent
dppRelayEventDecoder =
    Decode.map3 DppRelayEvent
        (defaultField "at" "" Decode.string)
        (defaultField "wire_id" "" Decode.string)
        (Decode.field "frame" dppRelayFrameDecoder)


dppRelayFrameDecoder : Decoder DppRelayFrame
dppRelayFrameDecoder =
    Decode.map4 DppRelayFrame
        (defaultField "enrollee_mac" "" Decode.string)
        (defaultField "freq_mhz" 0 Decode.int)
        (defaultField "frame_type" 0 Decode.int)
        (defaultField "bootstrap_method" "" Decode.string)


rfStatusDecoder : Decoder RfStatus
rfStatusDecoder =
    Decode.map3 RfStatus
        (optionalField "plan" rfPlanDecoder)
        (defaultField "telemetry" [] (Decode.list wireTelemetryRfDecoder))
        (defaultField "roaming_summary" Dict.empty (Decode.dict wireRoamingSummaryDecoder))


rfPlanDecoder : Decoder RfPlan
rfPlanDecoder =
    Decode.map5 RfPlan
        (Decode.field "version" Decode.int)
        (defaultField "computed_at" "" Decode.string)
        (optionalField "backhaul_channel" Decode.int)
        (optionalField "backhaul_band" Decode.string)
        (defaultField "assignments" Dict.empty (Decode.dict (Decode.dict radioAssignmentDecoder)))


radioAssignmentDecoder : Decoder RadioAssignment
radioAssignmentDecoder =
    Decode.map3 RadioAssignment
        (Decode.field "channel" Decode.int)
        (defaultField "htmode" "" Decode.string)
        (defaultField "txpower_dbm" 0 Decode.int)


wireTelemetryRfDecoder : Decoder WireTelemetry
wireTelemetryRfDecoder =
    Decode.map2 WireTelemetry
        (Decode.field "wire_id" Decode.string)
        (defaultField "radios" [] (Decode.list Decode.value) |> Decode.map List.length)


wireRoamingSummaryDecoder : Decoder WireRoamingSummary
wireRoamingSummaryDecoder =
    Decode.map4 WireRoamingSummary
        (defaultField "usteer_enabled" False Decode.bool)
        (defaultField "usteer_ssids" [] (Decode.list Decode.string))
        (defaultField "usteer_peer_addrs" [] (Decode.list Decode.string))
        (defaultField "bss" Dict.empty (Decode.dict (Decode.dict bssRoamingSummaryDecoder)))


bssRoamingSummaryDecoder : Decoder BssRoamingSummary
bssRoamingSummaryDecoder =
    Decode.map7 BssRoamingSummary
        (defaultField "macaddr" "" Decode.string)
        (defaultField "mobility_domain" "" Decode.string)
        (defaultField "nasid" "" Decode.string)
        (defaultField "wpa_key_mgmt" "" Decode.string)
        (defaultField "r0kh_count" 0 Decode.int)
        (defaultField "r1kh_count" 0 Decode.int)
        (defaultField "rrm_neighbors_count" 0 Decode.int)


upgradeRunDecoder : Decoder UpgradeRun
upgradeRunDecoder =
    Decode.succeed UpgradeRun
        |> andMap (Decode.field "run_id" Decode.string)
        |> andMap (Decode.field "target_release" Decode.string)
        |> andMap (Decode.field "state" Decode.string)
        |> andMap (defaultField "current_wave" 0 Decode.int)
        |> andMap (defaultField "total_waves" 0 Decode.int)
        |> andMap (defaultField "started_at" "" Decode.string)
        |> andMap (optionalField "finished_at" Decode.string)
        |> andMap (optionalField "error" Decode.string)
        |> andMap (defaultField "wires" [] (Decode.list upgradeWireStatusDecoder))


upgradeWireStatusDecoder : Decoder UpgradeWireStatus
upgradeWireStatusDecoder =
    Decode.succeed UpgradeWireStatus
        |> andMap (defaultField "run_id" "" Decode.string)
        |> andMap (Decode.field "wire_id" Decode.string)
        |> andMap (defaultField "wave" 0 Decode.int)
        |> andMap (Decode.field "state" Decode.string)
        |> andMap (optionalField "started_at" Decode.string)
        |> andMap (optionalField "finished_at" Decode.string)
        |> andMap (optionalField "from_version" Decode.string)
        |> andMap (optionalField "to_version" Decode.string)
        |> andMap (optionalField "error" Decode.string)


alertDecoder : Decoder AlertItem
alertDecoder =
    Decode.map7 AlertItem
        (Decode.field "id" Decode.int)
        (defaultField "at" "" Decode.string)
        (defaultField "wire_id" "" Decode.string)
        (defaultField "severity" "info" Decode.string)
        (defaultField "kind" "" Decode.string)
        (defaultField "message" "" Decode.string)
        (defaultField "acked" False Decode.bool)


telemetryPayloadDecoder : Decoder TelemetryPayload
telemetryPayloadDecoder =
    Decode.map2 TelemetryPayload
        (defaultField "snapshots" [] (Decode.list wireTelemetrySnapshotDecoder))
        (defaultField "alerts" [] (Decode.list alertDecoder))


wireTelemetrySnapshotDecoder : Decoder WireTelemetrySnapshot
wireTelemetrySnapshotDecoder =
    Decode.succeed WireTelemetrySnapshot
        |> andMap (Decode.field "wire_id" Decode.string)
        |> andMap (defaultField "collected_at" "" Decode.string)
        |> andMap (defaultField "connected" False Decode.bool)
        |> andMap (optionalField "memtotal_kb" Decode.int)
        |> andMap (optionalField "memavailable_kb" Decode.int)
        |> andMap (defaultField "oom_kill_count" 0 Decode.int)
        |> andMap (optionalField "degraded" Decode.bool)
        |> andMap (optionalField "uplink_state" Decode.string)
        |> andMap (optionalField "path_cost" Decode.int)
        |> andMap (optionalField "parent_id" Decode.string)
        |> andMap (optionalField "hop_count" Decode.int)
        |> andMap (defaultField "downstream_count" 0 Decode.int)
        |> andMap (optionalField "backhaul_phy_rate_mbps" Decode.int)
        |> andMap (defaultField "reparent_count_10m" 0 Decode.int)
        |> andMap (defaultField "rstp_tc_count" 0 Decode.int)
        |> andMap (optionalField "config_generation" Decode.int)
        |> andMap (optionalField "expected_generation" Decode.int)
        |> andMap (defaultField "config_drifted" False Decode.bool)
        |> andMap (defaultField "drifted_files" [] (Decode.list Decode.string))
        |> andMap (defaultField "rollback_count" 0 Decode.int)
        |> andMap (optionalField "last_rollback_reason" Decode.string)
        |> andMap (optionalField "firmware_version" Decode.string)


clusterStatusDecoder : Decoder ClusterStatus
clusterStatusDecoder =
    Decode.succeed ClusterStatus
        |> andMap (defaultField "enabled" False Decode.bool)
        |> andMap (defaultField "clustered" False Decode.bool)
        |> andMap (defaultField "is_leader" False Decode.bool)
        |> andMap (defaultField "role" "single" Decode.string)
        |> andMap (optionalField "node_id" Decode.int)
        |> andMap (optionalField "leader_id" Decode.int)
        |> andMap (optionalField "leader_http_addr" Decode.string)
        |> andMap (defaultField "current_term" 0 Decode.int)
        |> andMap (optionalField "last_applied" Decode.int)
        |> andMap (defaultField "voters" [] (Decode.list Decode.int))
        |> andMap (defaultField "learners" [] (Decode.list Decode.int))
        |> andMap (defaultField "nodes" Dict.empty (Decode.dict headNodeMetaDecoder))
        |> andMap (defaultField "auto_ha" (AutoHaStatus 0 3 [] 7) autoHaDecoder)


headNodeMetaDecoder : Decoder HeadNodeMeta
headNodeMetaDecoder =
    Decode.map5 HeadNodeMeta
        (defaultField "raft_addr" "" Decode.string)
        (defaultField "http_addr" "" Decode.string)
        (defaultField "mgmt_endpoint" "" Decode.string)
        (defaultField "pubkey_hex" "" Decode.string)
        (optionalField "head_id" Decode.string)


autoHaDecoder : Decoder AutoHaStatus
autoHaDecoder =
    Decode.map4 AutoHaStatus
        (defaultField "approved_wires" 0 Decode.int)
        (defaultField "target_voters" 3 Decode.int)
        (defaultField "caught_up_learners" [] (Decode.list Decode.int))
        (defaultField "max_voters" 7 Decode.int)


networksSnapshotDecoder : Decoder NetworksSnapshot
networksSnapshotDecoder =
    Decode.map3 NetworksSnapshot
        (optionalField "generation" Decode.int)
        (defaultField "networks" [] (Decode.list networkSummaryDecoder))
        (defaultField "wires" [] (Decode.list networkWireSummaryDecoder))


networkAssignedPortDecoder : Decoder NetworkAssignedPort
networkAssignedPortDecoder =
    Decode.map3 NetworkAssignedPort
        (Decode.field "wire_id" Decode.string)
        (defaultField "wire_name" "" Decode.string)
        (Decode.field "port" Decode.string)


networkSummaryDecoder : Decoder NetworkSummary
networkSummaryDecoder =
    Decode.succeed NetworkSummary
        |> andMap (Decode.field "name" Decode.string)
        |> andMap (defaultField "vlan" 0 Decode.int)
        |> andMap (optionalField "vlan_name" Decode.string)
        |> andMap (defaultField "kind" "main" Decode.string)
        |> andMap (defaultField "internet" True Decode.bool)
        |> andMap (defaultField "mdns_reflect" False Decode.bool)
        |> andMap (defaultField "allow_from_main" False Decode.bool)
        |> andMap (optionalField "ipv4_subnet" Decode.string)
        |> andMap (defaultField "security" "none" Decode.string)
        |> andMap (defaultField "has_passphrase" False Decode.bool)
        |> andMap (optionalField "radius_server" Decode.string)
        |> andMap (optionalField "radius_port" Decode.int)
        |> andMap (defaultField "has_radius_secret" False Decode.bool)
        |> andMap (defaultField "txpower" "auto" Decode.string)
        |> andMap (optionalField "txpower_dbm" Decode.int)
        |> andMap (defaultField "bands" [] (Decode.list Decode.string))
        |> andMap (defaultField "isolate" False Decode.bool)
        |> andMap (defaultField "assigned_ports" [] (Decode.list networkAssignedPortDecoder))


networkWireSummaryDecoder : Decoder NetworkWireSummary
networkWireSummaryDecoder =
    Decode.map7 NetworkWireSummary
        (Decode.field "wire_id" Decode.string)
        (defaultField "name" "" Decode.string)
        (optionalField "board" Decode.string)
        (defaultField "connected" False Decode.bool)
        (optionalField "wan_port" Decode.string)
        (defaultField "available_ports" [] (Decode.list Decode.string))
        (defaultField "port_assignments" Dict.empty (Decode.dict Decode.string))



-- ENCODING & DATA HELPERS


encodeNullableTrimmed : String -> Encode.Value
encodeNullableTrimmed raw =
    let
        trimmed =
            String.trim raw
    in
    if String.isEmpty trimmed then
        Encode.null

    else
        Encode.string trimmed


encodeNullableRaw : String -> Encode.Value
encodeNullableRaw raw =
    if String.isEmpty raw then
        Encode.null

    else
        Encode.string raw


isExpertOnlyTab : Tab -> Bool
isExpertOnlyTab tab =
    case tab of
        OverviewTab ->
            False

        WifiTab ->
            False

        _ ->
            True


normalizeNetworkKind : String -> String
normalizeNetworkKind raw =
    case String.toLower (String.trim raw) of
        "iot" ->
            "iot"

        "guest" ->
            "guest"

        _ ->
            "main"


defaultPolicyForKind : String -> { internet : Bool, mdnsReflect : Bool, allowFromMain : Bool, isolate : Bool }
defaultPolicyForKind raw =
    case normalizeNetworkKind raw of
        "iot" ->
            { internet = True
            , mdnsReflect = True
            , allowFromMain = True
            , isolate = False
            }

        "guest" ->
            { internet = True
            , mdnsReflect = False
            , allowFromMain = False
            , isolate = True
            }

        _ ->
            { internet = True
            , mdnsReflect = False
            , allowFromMain = False
            , isolate = False
            }


networkKindLabel : String -> String
networkKindLabel raw =
    case normalizeNetworkKind raw of
        "iot" ->
            "IoT"

        "guest" ->
            "Guest"

        _ ->
            "Main"


networkKindSummary : String -> String
networkKindSummary raw =
    case normalizeNetworkKind raw of
        "iot" ->
            "Smart home — isolated VLAN; Main can reach IoT and AirPlay/HomeKit/Cast discovery works automatically, while IoT cannot reach Main."

        "guest" ->
            "Guest hotspot — Internet only; blocked from all local networks and isolated from other guests on Wi-Fi and Ethernet."

        _ ->
            "Trusted network — full local and Internet access; can reach IoT devices."


isPskSecurity : String -> Bool
isPskSecurity sec =
    List.member sec [ "sae-mixed", "sae", "psk2" ]


isEnterpriseSecurity : String -> Bool
isEnterpriseSecurity sec =
    List.member sec [ "wpa3-mixed", "wpa3", "wpa2" ]


securityLabel : String -> String
securityLabel sec =
    case sec of
        "sae-mixed" ->
            "WPA2 / WPA3"

        "sae" ->
            "WPA3 Personal"

        "psk2" ->
            "WPA2 Personal"

        "wpa3-mixed" ->
            "WPA2/WPA3 Enterprise"

        "wpa3" ->
            "WPA3 Enterprise"

        "wpa2" ->
            "WPA2 Enterprise"

        "none" ->
            "Open"

        other ->
            other


powerDisplay : NetworkSummary -> String
powerDisplay net =
    case net.txpowerDbm of
        Just dbm ->
            "Power: " ++ String.fromInt dbm ++ " dBm"

        Nothing ->
            let
                preset =
                    case String.toLower net.txpower of
                        "low" ->
                            "Low"

                        "medium" ->
                            "Medium"

                        "high" ->
                            "High"

                        _ ->
                            "Auto"
            in
            "Power: " ++ preset


formatBands : List String -> String
formatBands bands =
    if List.isEmpty bands then
        "All bands"

    else
        bands
            |> List.map
                (\b ->
                    case b of
                        "2g" ->
                            "2.4 GHz"

                        "5g" ->
                            "5 GHz"

                        "6g" ->
                            "6 GHz"

                        other ->
                            other
                )
            |> String.join " / "


wireDisplayName : String -> String -> String
wireDisplayName name wireId =
    if String.isEmpty (String.trim name) then
        wireId

    else
        name


deviceUplinkSummary : Maybe WireFabricLive -> String
deviceUplinkSummary maybeLive =
    case maybeLive of
        Nothing ->
            "—"

        Just live ->
            let
                parts =
                    List.filterMap identity
                        [ if live.isRoot == Just True then
                            Just "root"

                          else
                            Nothing
                        , live.uplinkState
                        , live.hopCount
                            |> Maybe.map (\h -> String.fromInt h ++ " hop" ++ plural h)
                        ]
            in
            if List.isEmpty parts then
                "—"

            else
                String.join " · " parts


portsForWire : NetworkWireSummary -> List String
portsForWire wire =
    let
        assignedKeys =
            Dict.keys wire.portAssignments

        extras =
            List.filter (\p -> not (List.member p wire.availablePorts)) assignedKeys
    in
    wire.availablePorts ++ extras


validateNetworkForm : NetworkForm -> Result String ()
validateNetworkForm f =
    let
        name =
            String.trim f.name

        isEditing =
            f.originalName /= Nothing

        passLen =
            String.length f.passphrase

        radServer =
            String.trim f.radiusServer

        radPortTrimmed =
            String.trim f.radiusPort

        dbmTrimmed =
            String.trim f.txpowerDbm

        vlanTrimmed =
            String.trim f.vlan
    in
    if String.isEmpty name then
        Err "Network name (SSID) is required."

    else if String.length name > 32 then
        Err "Network name (SSID) must be 32 characters or fewer."

    else if isPskSecurity f.security && passLen == 0 && not (isEditing && f.hasPassphrase) then
        Err "Password is required (8–63 characters)."

    else if isPskSecurity f.security && passLen > 0 && (passLen < 8 || passLen > 63) then
        Err "Password must be 8–63 characters."

    else if isEnterpriseSecurity f.security && String.isEmpty radServer then
        Err "RADIUS server is required for Enterprise security."

    else if isEnterpriseSecurity f.security && not (String.isEmpty radPortTrimmed) && not (validPort radPortTrimmed) then
        Err "RADIUS port must be between 1 and 65535."

    else if isEnterpriseSecurity f.security && String.isEmpty f.radiusSecret && not (isEditing && f.hasRadiusSecret) then
        Err "RADIUS secret is required for Enterprise security."

    else if not (String.isEmpty dbmTrimmed) && not (validRange 1 30 dbmTrimmed) then
        Err "Exact power (dBm) must be between 1 and 30."

    else if not (String.isEmpty vlanTrimmed) && not (validRange 2 4094 vlanTrimmed) then
        Err "VLAN ID must be between 2 and 4094."

    else
        Ok ()


validRange : Int -> Int -> String -> Bool
validRange lo hi raw =
    case String.toInt raw of
        Just n ->
            n >= lo && n <= hi

        Nothing ->
            False


validPort : String -> Bool
validPort =
    validRange 1 65535


activeSite : StatusSnapshot -> Maybe SiteStatus
activeSite snap =
    List.head snap.sites


allWires : StatusSnapshot -> List WireStatus
allWires snap =
    List.concatMap .wires snap.sites


findWire : String -> List WireStatus -> Maybe WireStatus
findWire wireId wires =
    case List.filter (\w -> w.wireId == wireId) wires of
        match :: _ ->
            Just match

        [] ->
            List.head wires


pendingWireCount : LoadState FabricStatus -> Int
pendingWireCount state =
    case state of
        Loaded fab ->
            List.length fab.pending

        _ ->
            0


normalizeClusterRole : ClusterStatus -> String
normalizeClusterRole c =
    if not c.clustered || c.role == "single" then
        "standalone"

    else
        c.role


clusterRoleText : LoadState ClusterStatus -> String
clusterRoleText state =
    case state of
        Loaded c ->
            normalizeClusterRole c

        _ ->
            "standalone"


networkKey : WifiNetwork -> String
networkKey net =
    net.ssid ++ "\u{0000}" ++ net.band


isSafeHttpUrl : String -> Bool
isSafeHttpUrl raw =
    let
        lower =
            String.toLower (String.trim raw)
    in
    String.startsWith "http://" lower || String.startsWith "https://" lower


plural : Int -> String
plural n =
    if n == 1 then
        ""

    else
        "s"


nonEmptyOrDash : String -> String
nonEmptyOrDash s =
    let
        t =
            String.trim s
    in
    if String.isEmpty t then
        "—"

    else
        t


truncateStr : Int -> String -> String
truncateStr maxLen s =
    let
        t =
            String.trim s
    in
    if String.isEmpty t then
        "—"

    else if String.length t <= maxLen then
        t

    else
        String.left maxLen t ++ "…"


shortTimestamp : String -> String
shortTimestamp raw =
    let
        t =
            String.trim raw
    in
    if String.isEmpty t then
        "—"

    else
        t
            |> String.replace "T" " "
            |> String.replace "Z" ""
            |> String.left 19


formatMemKb : Int -> String
formatMemKb kb =
    if kb >= 1024 then
        let
            mibTenths =
                round (toFloat kb / 102.4)

            whole =
                mibTenths // 10

            frac =
                modBy 10 mibTenths
        in
        String.fromInt whole ++ "." ++ String.fromInt frac ++ " MiB"

    else
        String.fromInt kb ++ " KiB"


formatIntList : List Int -> String
formatIntList xs =
    if List.isEmpty xs then
        "none"

    else
        xs |> List.map String.fromInt |> String.join ", "


parseIntList : String -> Result String (List Int)
parseIntList raw =
    let
        tokens =
            raw
                |> String.split ","
                |> List.map String.trim
                |> List.filter (not << String.isEmpty)

        step tok acc =
            case acc of
                Err e ->
                    Err e

                Ok vals ->
                    case String.toInt tok of
                        Just n ->
                            if n > 0 then
                                Ok (n :: vals)

                            else
                                Err ("Invalid node ID: " ++ tok)

                        Nothing ->
                            Err ("Invalid node ID: " ++ tok)
    in
    List.foldl step (Ok []) tokens
        |> Result.map List.reverse
