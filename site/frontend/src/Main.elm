port module Main exposing (main)

import Browser
import Browser.Dom as Dom
import Browser.Navigation as Nav
import Dict exposing (Dict)
import Html exposing (Html, a, button, code, div, h1, h2, h3, header, input, li, main_, nav, ol, p, section, span, strong, text)
import Html.Attributes exposing (attribute, class, classList, disabled, download, href, placeholder, rel, style, target, type_, value)
import Html.Events exposing (on, onClick, onInput)
import Http
import Json.Decode as Decode exposing (Decoder)
import Json.Encode as Encode
import RemoteData exposing (RemoteData(..), WebData)
import Set exposing (Set)
import Task
import Time
import Url
import Url.Parser as Parser exposing ((</>), (<?>))
import Url.Parser.Query as Query


port copyText : String -> Cmd msg


port scrollDeviceIntoView : String -> Cmd msg


port mountTurnstile : String -> Cmd msg


port resetTurnstile : () -> Cmd msg


port unmountTurnstile : () -> Cmd msg


port triggerDownload : String -> Cmd msg


port turnstileToken : (String -> msg) -> Sub msg


port turnstileExpired : (() -> msg) -> Sub msg


port turnstileError : (String -> msg) -> Sub msg


main : Program () Model Msg
main =
    Browser.application
        { init = init
        , update = update
        , subscriptions = subscriptions
        , view = view
        , onUrlRequest = OnUrlRequest
        , onUrlChange = OnUrlChange
        }



-- CONSTANTS


pageSize : Int
pageSize =
    30


scrollLoadThresholdPx : Float
scrollLoadThresholdPx =
    160


pollIntervalMs : Float
pollIntervalMs =
    2500


elapsedIntervalMs : Float
elapsedIntervalMs =
    1000


copiedResetMs : Float
copiedResetMs =
    2000


arches : List String
arches =
    [ "aarch64", "armv7", "x86_64" ]


type alias FeatureOption =
    { id : String
    , label : String
    , shortLabel : String
    }


featureOptions : List FeatureOption
featureOptions =
    [ { id = "controller", label = "Controller", shortLabel = "Controller" }
    , { id = "tailscale", label = "Tailscale", shortLabel = "Tailscale" }
    , { id = "multiwan", label = "Multi-WAN", shortLabel = "Multi-WAN" }
    ]


validFeatureIds : Set String
validFeatureIds =
    featureOptions
        |> List.map .id
        |> Set.fromList



-- MODEL


type alias Device =
    { id : String
    , target : String
    , arch : String
    , openwrtArch : String
    , vendor : String
    , model : String
    , title : String
    }


type alias Catalog =
    { release : String
    , count : Int
    , feedArches : List String
    , turnstileSiteKey : Maybe String
    , devices : List Device
    }


type alias CachedBuild =
    { features : List String
    , downloadUrl : String
    , bundleUrl : Maybe String
    , filename : String
    , sha256 : String
    , size : Int
    , stockOpenwrtUrl : String
    , builtAt : String
    }


type alias BuildResult =
    { cached : Bool
    , downloadUrl : String
    , bundleUrl : Maybe String
    , filename : String
    , sha256 : String
    , size : Int
    , stockOpenwrtUrl : String
    , builtAt : String
    }


type CopiedTarget
    = CopiedSha256
    | CopiedVerify


type BuildResponse
    = BuildReady BuildResult
    | BuildBuilding
        { requestHash : String
        , detail : String
        , imagebuilderStatus : Maybe String
        , queuePosition : Maybe Int
        }


type BuildState
    = Idle
    | Requesting Int
    | Building
        { requestHash : String
        , detail : String
        , imagebuilderStatus : Maybe String
        , queuePosition : Maybe Int
        , elapsedSeconds : Int
        }
    | Ready BuildResult
    | BuildFailed String


type alias BuildStage =
    { step : Int
    , percent : Int
    , shortLabel : String
    , label : String
    , defaultDetail : Maybe String
    }


buildStages : List ( Int, String )
buildStages =
    [ ( 1, "Queued" )
    , ( 2, "Prepare" )
    , ( 3, "ImageBuilder" )
    , ( 4, "Build" )
    , ( 5, "Finalize" )
    ]


buildStageForStatus : Maybe String -> BuildStage
buildStageForStatus maybeStatus =
    case Maybe.map (String.trim >> String.toLower) maybeStatus of
        Just "init_container" ->
            { step = 2
            , percent = 28
            , shortLabel = "Prepare"
            , label = "Preparing build environment"
            , defaultDetail = Nothing
            }

        Just "container_setup" ->
            { step = 2
            , percent = 28
            , shortLabel = "Prepare"
            , label = "Preparing build environment"
            , defaultDetail = Nothing
            }

        Just "validate_revision" ->
            { step = 2
            , percent = 28
            , shortLabel = "Prepare"
            , label = "Validating manifest"
            , defaultDetail = Nothing
            }

        Just "validate_manifest" ->
            { step = 2
            , percent = 28
            , shortLabel = "Prepare"
            , label = "Validating manifest"
            , defaultDetail = Nothing
            }

        Just "download_imagebuilder" ->
            { step = 3
            , percent = 50
            , shortLabel = "ImageBuilder"
            , label = "Downloading ImageBuilder"
            , defaultDetail = Just "Downloading OpenWrt ImageBuilder (first build for this target takes longer)"
            }

        Just "unpack_imagebuilder" ->
            { step = 3
            , percent = 50
            , shortLabel = "ImageBuilder"
            , label = "Unpacking ImageBuilder"
            , defaultDetail = Just "Unpacking OpenWrt ImageBuilder"
            }

        Just "calculate_packages_hash" ->
            { step = 4
            , percent = 75
            , shortLabel = "Build"
            , label = "Resolving packages"
            , defaultDetail = Nothing
            }

        Just "building_image" ->
            { step = 4
            , percent = 75
            , shortLabel = "Build"
            , label = "Building image"
            , defaultDetail = Nothing
            }

        Just "signing_images" ->
            { step = 5
            , percent = 92
            , shortLabel = "Finalize"
            , label = "Signing image"
            , defaultDetail = Just "Finalizing and caching image on Headwires CDN"
            }

        Just "done" ->
            { step = 5
            , percent = 92
            , shortLabel = "Finalize"
            , label = "Finalizing & caching"
            , defaultDetail = Just "Caching signed image on Headwires CDN"
            }

        _ ->
            { step = 1
            , percent = 12
            , shortLabel = "Queued"
            , label = "Queued"
            , defaultDetail = Nothing
            }


type alias DeviceKey =
    ( String, String )


type alias Model =
    { key : Nav.Key
    , catalog : WebData Catalog
    , cachedBuilds : WebData (List CachedBuild)
    , query : String
    , archFilter : Maybe String
    , visibleCount : Int
    , selected : Maybe Device
    , pendingDevice : Maybe DeviceKey
    , features : Set String
    , buildState : BuildState
    , copied : Maybe CopiedTarget
    , turnstileToken : Maybe String
    , turnstileFailed : Bool
    , downloadPending : Bool
    , downloadError : Maybe String
    , autoDownloadUrl : Maybe String
    }


init : () -> Url.Url -> Nav.Key -> ( Model, Cmd Msg )
init _ url key =
    let
        parsed =
            parseUrl url
    in
    ( { key = key
      , catalog = Loading
      , cachedBuilds = NotAsked
      , query = parsed.query
      , archFilter = parsed.archFilter
      , visibleCount = pageSize
      , selected = Nothing
      , pendingDevice = parsed.deviceKey
      , features = parsed.features
      , buildState = Idle
      , copied = Nothing
      , turnstileToken = Nothing
      , turnstileFailed = False
      , downloadPending = False
      , downloadError = Nothing
      , autoDownloadUrl = Nothing
      }
    , fetchCatalog
    )



-- MSG


type alias ScrollMetrics =
    { scrollTop : Float
    , clientHeight : Float
    , scrollHeight : Float
    }


type Msg
    = GotCatalog (WebData Catalog)
    | GotCachedBuilds DeviceKey (WebData (List CachedBuild))
    | QueryChanged String
    | ArchSelected (Maybe String)
    | ListScrolled ScrollMetrics
    | DeviceSelected Device
    | ClearSelection
    | ToggleFeature String
    | SelectCachedVariant (List String)
    | StartBuild
    | GotBuildResponse DeviceKey (List String) (Result String BuildResponse)
    | RequestDownload String
    | GotDownloadToken String (Result String String)
    | TurnstileToken String
    | TurnstileExpired
    | TurnstileError String
    | PollBuild Time.Posix
    | TickElapsed Time.Posix
    | CopyValue CopiedTarget String
    | ResetCopied Time.Posix
    | OnUrlRequest Browser.UrlRequest
    | OnUrlChange Url.Url
    | NoOp



-- URL CODEC


type alias UrlParams =
    { query : String
    , archFilter : Maybe String
    , features : Set String
    , deviceKey : Maybe DeviceKey
    }


archDict : Dict String String
archDict =
    arches
        |> List.map (\a -> ( a, a ))
        |> Dict.fromList


parseFeaturesQuery : Maybe String -> Set String
parseFeaturesQuery maybeRaw =
    case maybeRaw of
        Nothing ->
            Set.empty

        Just raw ->
            raw
                |> String.split ","
                |> List.map String.trim
                |> List.filter (\f -> Set.member f validFeatureIds)
                |> Set.fromList


queryParamsParser : Query.Parser ( String, Maybe String, Set String )
queryParamsParser =
    Query.map3
        (\maybeQ maybeArch maybeFeatures ->
            ( Maybe.withDefault "" maybeQ
            , maybeArch
            , parseFeaturesQuery maybeFeatures
            )
        )
        (Query.string "q")
        (Query.enum "arch" archDict)
        (Query.string "features")


deviceRouteParser : Parser.Parser (DeviceKey -> a) a
deviceRouteParser =
    Parser.map
        (\t1 t2 devId -> ( t1 ++ "/" ++ t2, devId ))
        (Parser.s "device" </> Parser.string </> Parser.string </> Parser.string)


routeParser : Parser.Parser (UrlParams -> a) a
routeParser =
    Parser.oneOf
        [ Parser.map
            (\( query, archFilter, features ) ->
                { query = query
                , archFilter = archFilter
                , features = features
                , deviceKey = Nothing
                }
            )
            (Parser.top <?> queryParamsParser)
        , Parser.map
            (\key ( query, archFilter, features ) ->
                { query = query
                , archFilter = archFilter
                , features = features
                , deviceKey = Just key
                }
            )
            (deviceRouteParser <?> queryParamsParser)
        ]


parseUrl : Url.Url -> UrlParams
parseUrl url =
    Parser.parse routeParser url
        |> Maybe.withDefault
            { query = ""
            , archFilter = Nothing
            , features = Set.empty
            , deviceKey = Nothing
            }


selectedDeviceKey : Model -> Maybe DeviceKey
selectedDeviceKey model =
    case model.selected of
        Just dev ->
            Just (deviceKey dev)

        Nothing ->
            model.pendingDevice


toUrl : Model -> String
toUrl model =
    let
        hasDevice =
            selectedDeviceKey model /= Nothing

        path =
            case selectedDeviceKey model of
                Just ( targetPath, deviceId ) ->
                    case String.split "/" targetPath of
                        [ t1, t2 ] ->
                            "/device/"
                                ++ Url.percentEncode t1
                                ++ "/"
                                ++ Url.percentEncode t2
                                ++ "/"
                                ++ Url.percentEncode deviceId

                        _ ->
                            "/"

                Nothing ->
                    "/"

        featureList =
            Set.toList model.features

        queryParts =
            List.filterMap identity
                [ if String.isEmpty model.query then
                    Nothing

                  else
                    Just ("q=" ++ Url.percentEncode model.query)
                , Maybe.map (\arch -> "arch=" ++ Url.percentEncode arch) model.archFilter
                , if hasDevice && not (List.isEmpty featureList) then
                    Just ("features=" ++ String.join "," featureList)

                  else
                    Nothing
                ]
    in
    if List.isEmpty queryParts then
        path

    else
        path ++ "?" ++ String.join "&" queryParts


isExternalPath : String -> Bool
isExternalPath path =
    String.startsWith "/downloads/" path
        || String.startsWith "/api/" path
        || path
        == "/cosign.pub"



-- UPDATE


deviceKey : Device -> DeviceKey
deviceKey d =
    ( d.target, d.id )


deviceRowId : Device -> String
deviceRowId d =
    "device-" ++ String.replace "/" "-" d.target ++ "-" ++ d.id


isSelectedKey : DeviceKey -> Maybe Device -> Bool
isSelectedKey key maybeDevice =
    case maybeDevice of
        Just d ->
            deviceKey d == key

        Nothing ->
            False


findDeviceByKey : DeviceKey -> List Device -> Maybe Device
findDeviceByKey key devices =
    case devices of
        [] ->
            Nothing

        d :: rest ->
            if deviceKey d == key then
                Just d

            else
                findDeviceByKey key rest


findIndex : (a -> Bool) -> List a -> Maybe Int
findIndex pred list =
    findIndexHelper pred 0 list


findIndexHelper : (a -> Bool) -> Int -> List a -> Maybe Int
findIndexHelper pred idx list =
    case list of
        [] ->
            Nothing

        x :: rest ->
            if pred x then
                Just idx

            else
                findIndexHelper pred (idx + 1) rest


visibleCountCovering : Device -> List Device -> String -> Maybe String -> Int -> Int
visibleCountCovering targetDev allDevices query archFilter currentVisible =
    let
        filtered =
            filterDevices query archFilter allDevices

        targetKey =
            deviceKey targetDev
    in
    case findIndex (\d -> deviceKey d == targetKey) filtered of
        Just idx ->
            let
                needed =
                    ((idx // pageSize) + 1) * pageSize
            in
            max currentVisible needed

        Nothing ->
            currentVisible


scrollToDeviceCmd : Device -> Cmd Msg
scrollToDeviceCmd device =
    scrollDeviceIntoView (deviceRowId device)


resetListScrollCmd : Cmd Msg
resetListScrollCmd =
    Dom.setViewportOf "device-list" 0 0
        |> Task.attempt (\_ -> NoOp)


scrollMetricsDecoder : Decoder ScrollMetrics
scrollMetricsDecoder =
    Decode.map3 ScrollMetrics
        (Decode.at [ "target", "scrollTop" ] Decode.float)
        (Decode.at [ "target", "clientHeight" ] Decode.float)
        (Decode.at [ "target", "scrollHeight" ] Decode.float)


onListScroll : Html.Attribute Msg
onListScroll =
    on "scroll" (Decode.map ListScrolled scrollMetricsDecoder)


clearDownloadState : Model -> Model
clearDownloadState model =
    { model
        | turnstileToken = Nothing
        , turnstileFailed = False
        , downloadPending = False
        , downloadError = Nothing
        , autoDownloadUrl = Nothing
    }


clearSelectionState : Model -> Model
clearSelectionState model =
    { model
        | selected = Nothing
        , pendingDevice = Nothing
        , cachedBuilds = NotAsked
        , buildState = Idle
        , copied = Nothing
    }
        |> clearDownloadState


resetHomeState : Model -> Model
resetHomeState model =
    { model
        | query = ""
        , archFilter = Nothing
        , features = Set.empty
        , visibleCount = pageSize
    }
        |> clearSelectionState


isHomeParams : UrlParams -> Bool
isHomeParams parsed =
    parsed.deviceKey
        == Nothing
        && String.isEmpty parsed.query
        && parsed.archFilter
        == Nothing
        && Set.isEmpty parsed.features


selectDeviceState : Device -> Model -> Model
selectDeviceState device model =
    { model
        | selected = Just device
        , pendingDevice = Nothing
        , cachedBuilds = Loading
        , buildState = Idle
        , copied = Nothing
    }
        |> clearDownloadState


getTurnstileSiteKey : Model -> Maybe String
getTurnstileSiteKey model =
    case model.catalog of
        Success catalog ->
            catalog.turnstileSiteKey

        _ ->
            Nothing


syncTurnstileCmd : Model -> Model -> Cmd Msg
syncTurnstileCmd oldModel newModel =
    case getTurnstileSiteKey newModel of
        Nothing ->
            Cmd.none

        Just siteKey ->
            let
                wasReady =
                    activeReadyResult oldModel /= Nothing

                isReady =
                    activeReadyResult newModel /= Nothing

                selectionOrFeaturesChanged =
                    selectedDeviceKey oldModel
                        /= selectedDeviceKey newModel
                        || oldModel.features
                        /= newModel.features
            in
            if not isReady && wasReady then
                unmountTurnstile ()

            else if isReady && (not wasReady || selectionOrFeaturesChanged) then
                mountTurnstile siteKey

            else
                Cmd.none


cachedBuildToResult : CachedBuild -> BuildResult
cachedBuildToResult cached =
    { cached = True
    , downloadUrl = cached.downloadUrl
    , bundleUrl = cached.bundleUrl
    , filename = cached.filename
    , sha256 = cached.sha256
    , size = cached.size
    , stockOpenwrtUrl = cached.stockOpenwrtUrl
    , builtAt = cached.builtAt
    }


buildResultToCached : List String -> BuildResult -> CachedBuild
buildResultToCached features res =
    { features = List.sort features
    , downloadUrl = res.downloadUrl
    , bundleUrl = res.bundleUrl
    , filename = res.filename
    , sha256 = res.sha256
    , size = res.size
    , stockOpenwrtUrl = res.stockOpenwrtUrl
    , builtAt = res.builtAt
    }


sortCachedBuilds : List CachedBuild -> List CachedBuild
sortCachedBuilds list =
    List.sortWith
        (\a b ->
            case compare (List.length a.features) (List.length b.features) of
                EQ ->
                    compare (String.join "," a.features) (String.join "," b.features)

                other ->
                    other
        )
        list


upsertCachedBuild : CachedBuild -> WebData (List CachedBuild) -> WebData (List CachedBuild)
upsertCachedBuild entry existing =
    let
        targetFeatures =
            List.sort entry.features

        normalizedEntry =
            { entry | features = targetFeatures }
    in
    case existing of
        Success list ->
            let
                withoutSame =
                    List.filter (\item -> List.sort item.features /= targetFeatures) list
            in
            Success (sortCachedBuilds (normalizedEntry :: withoutSame))

        _ ->
            Success [ normalizedEntry ]


findMatchingCached : Set String -> WebData (List CachedBuild) -> Maybe CachedBuild
findMatchingCached selectedFeatures cachedBuilds =
    case cachedBuilds of
        Success list ->
            let
                wanted =
                    Set.toList selectedFeatures
            in
            list
                |> List.filter (\item -> List.sort item.features == wanted)
                |> List.head

        _ ->
            Nothing


activeReadyResult : Model -> Maybe BuildResult
activeReadyResult model =
    case model.buildState of
        Ready res ->
            Just res

        Idle ->
            findMatchingCached model.features model.cachedBuilds
                |> Maybe.map cachedBuildToResult

        _ ->
            Nothing


update : Msg -> Model -> ( Model, Cmd Msg )
update msg model =
    let
        ( nextModel, cmd ) =
            updateCore msg model
    in
    ( nextModel
    , Cmd.batch [ cmd, syncTurnstileCmd model nextModel ]
    )


updateCore : Msg -> Model -> ( Model, Cmd Msg )
updateCore msg model =
    case msg of
        GotCatalog (Success catalog) ->
            case model.pendingDevice of
                Nothing ->
                    ( { model | catalog = Success catalog }, Cmd.none )

                Just key ->
                    case findDeviceByKey key catalog.devices of
                        Nothing ->
                            ( { model
                                | catalog = Success catalog
                                , pendingDevice = Nothing
                              }
                            , Cmd.none
                            )

                        Just dev ->
                            let
                                nextVisible =
                                    visibleCountCovering dev catalog.devices model.query model.archFilter model.visibleCount
                            in
                            ( { model
                                | catalog = Success catalog
                                , selected = Just dev
                                , pendingDevice = Nothing
                                , cachedBuilds = Loading
                                , visibleCount = nextVisible
                              }
                            , Cmd.batch
                                [ scrollToDeviceCmd dev
                                , fetchCachedBuilds dev
                                ]
                            )

        GotCatalog other ->
            ( { model | catalog = other }, Cmd.none )

        GotCachedBuilds key webData ->
            if not (isSelectedKey key model.selected) then
                ( model, Cmd.none )

            else
                ( { model | cachedBuilds = webData }, Cmd.none )

        QueryChanged q ->
            let
                baseModel =
                    if model.selected /= Nothing || model.pendingDevice /= Nothing then
                        clearSelectionState model

                    else
                        model

                nextModel =
                    { baseModel | query = q, visibleCount = pageSize }
            in
            ( nextModel
            , Cmd.batch
                [ Nav.replaceUrl model.key (toUrl nextModel)
                , resetListScrollCmd
                ]
            )

        ArchSelected maybeArch ->
            if maybeArch == model.archFilter then
                ( model, Cmd.none )

            else
                let
                    selectedStillMatches =
                        case ( maybeArch, model.selected ) of
                            ( Just arch, Just dev ) ->
                                dev.arch == arch

                            _ ->
                                True

                    baseModel =
                        if selectedStillMatches then
                            model

                        else
                            clearSelectionState model

                    nextModel =
                        { baseModel | archFilter = maybeArch, visibleCount = pageSize }
                in
                ( nextModel
                , Cmd.batch
                    [ Nav.pushUrl model.key (toUrl nextModel)
                    , resetListScrollCmd
                    ]
                )

        ListScrolled metrics ->
            let
                distanceFromBottom =
                    metrics.scrollHeight - metrics.scrollTop - metrics.clientHeight
            in
            if distanceFromBottom <= scrollLoadThresholdPx then
                case model.catalog of
                    Success catalog ->
                        let
                            total =
                                List.length (filterDevices model.query model.archFilter catalog.devices)
                        in
                        if model.visibleCount < total then
                            ( { model | visibleCount = min total (model.visibleCount + pageSize) }
                            , Cmd.none
                            )

                        else
                            ( model, Cmd.none )

                    _ ->
                        ( model, Cmd.none )

            else
                ( model, Cmd.none )

        DeviceSelected device ->
            if isSelectedKey (deviceKey device) model.selected then
                let
                    nextModel =
                        clearSelectionState model
                in
                ( nextModel
                , Nav.pushUrl model.key (toUrl nextModel)
                )

            else
                let
                    nextModel =
                        selectDeviceState device model
                in
                ( nextModel
                , Cmd.batch
                    [ Nav.pushUrl model.key (toUrl nextModel)
                    , fetchCachedBuilds device
                    ]
                )

        ClearSelection ->
            let
                nextModel =
                    clearSelectionState model
            in
            ( nextModel
            , Nav.pushUrl model.key (toUrl nextModel)
            )

        ToggleFeature featureId ->
            let
                nextFeatures =
                    if Set.member featureId model.features then
                        Set.remove featureId model.features

                    else
                        Set.insert featureId model.features

                nextModel =
                    { model
                        | features = nextFeatures
                        , buildState = Idle
                        , copied = Nothing
                    }
                        |> clearDownloadState
            in
            ( nextModel
            , Nav.replaceUrl model.key (toUrl nextModel)
            )

        SelectCachedVariant variantFeatures ->
            let
                nextFeatures =
                    variantFeatures
                        |> List.filter (\f -> Set.member f validFeatureIds)
                        |> Set.fromList

                nextModel =
                    { model
                        | features = nextFeatures
                        , buildState = Idle
                        , copied = Nothing
                    }
                        |> clearDownloadState
            in
            ( nextModel
            , Nav.replaceUrl model.key (toUrl nextModel)
            )

        StartBuild ->
            case model.selected of
                Nothing ->
                    ( model, Cmd.none )

                Just device ->
                    ( { model | buildState = Requesting 0, copied = Nothing }
                    , startBuild device (Set.toList model.features)
                    )

        GotBuildResponse key reqFeatures result ->
            if not (isSelectedKey key model.selected) || reqFeatures /= Set.toList model.features then
                ( model, Cmd.none )

            else
                case model.buildState of
                    Idle ->
                        ( model, Cmd.none )

                    Ready _ ->
                        ( model, Cmd.none )

                    currentState ->
                        let
                            currentElapsed =
                                case currentState of
                                    Requesting secs ->
                                        secs

                                    Building { elapsedSeconds } ->
                                        elapsedSeconds

                                    _ ->
                                        0
                        in
                        case result of
                            Ok (BuildReady buildResult) ->
                                ( { model
                                    | buildState = Ready buildResult
                                    , cachedBuilds =
                                        upsertCachedBuild
                                            (buildResultToCached reqFeatures buildResult)
                                            model.cachedBuilds
                                  }
                                , Cmd.none
                                )

                            Ok (BuildBuilding info) ->
                                let
                                    ( nextStatus, nextQueuePos, nextDetail ) =
                                        case currentState of
                                            Building prev ->
                                                let
                                                    prevStep =
                                                        (buildStageForStatus prev.imagebuilderStatus).step

                                                    incomingStep =
                                                        (buildStageForStatus info.imagebuilderStatus).step

                                                    useIncomingStatus =
                                                        info.imagebuilderStatus /= Nothing && incomingStep >= prevStep

                                                    chosenStatus =
                                                        if useIncomingStatus then
                                                            info.imagebuilderStatus

                                                        else if prev.imagebuilderStatus /= Nothing then
                                                            prev.imagebuilderStatus

                                                        else
                                                            info.imagebuilderStatus

                                                    chosenDetail =
                                                        if
                                                            (not useIncomingStatus && prevStep > 1 && not (String.isEmpty prev.detail))
                                                                || String.isEmpty (String.trim info.detail)
                                                        then
                                                            prev.detail

                                                        else
                                                            info.detail

                                                    chosenQueuePos =
                                                        if (buildStageForStatus chosenStatus).step > 1 then
                                                            Nothing

                                                        else
                                                            case info.queuePosition of
                                                                Just n ->
                                                                    Just n

                                                                Nothing ->
                                                                    prev.queuePosition
                                                in
                                                ( chosenStatus, chosenQueuePos, chosenDetail )

                                            _ ->
                                                ( info.imagebuilderStatus, info.queuePosition, info.detail )
                                in
                                ( { model
                                    | buildState =
                                        Building
                                            { requestHash = info.requestHash
                                            , detail = nextDetail
                                            , imagebuilderStatus = nextStatus
                                            , queuePosition = nextQueuePos
                                            , elapsedSeconds = currentElapsed
                                            }
                                  }
                                , Cmd.none
                                )

                            Err err ->
                                ( { model | buildState = BuildFailed err }, Cmd.none )

        RequestDownload downloadUrl ->
            case getTurnstileSiteKey model of
                Nothing ->
                    ( { model | downloadError = Nothing }
                    , triggerDownload downloadUrl
                    )

                Just siteKey ->
                    if model.downloadPending then
                        ( model, Cmd.none )

                    else
                        case model.turnstileToken of
                            Just token ->
                                ( { model
                                    | downloadPending = True
                                    , downloadError = Nothing
                                    , autoDownloadUrl = Nothing
                                  }
                                , requestDownloadToken downloadUrl token
                                )

                            Nothing ->
                                ( { model
                                    | downloadPending = True
                                    , downloadError = Nothing
                                    , autoDownloadUrl = Just downloadUrl
                                    , turnstileFailed = False
                                  }
                                , if model.turnstileFailed then
                                    mountTurnstile siteKey

                                  else
                                    Cmd.none
                                )

        GotDownloadToken reqUrl result ->
            let
                isCurrentDownload =
                    (activeReadyResult model |> Maybe.map .downloadUrl) == Just reqUrl
            in
            if not isCurrentDownload then
                ( model, Cmd.none )

            else
                case result of
                    Ok signedUrl ->
                        ( { model
                            | turnstileToken = Nothing
                            , turnstileFailed = False
                            , downloadPending = False
                            , downloadError = Nothing
                            , autoDownloadUrl = Nothing
                          }
                        , Cmd.batch
                            [ triggerDownload signedUrl
                            , resetTurnstile ()
                            ]
                        )

                    Err errMsg ->
                        ( { model
                            | turnstileToken = Nothing
                            , turnstileFailed = False
                            , downloadPending = False
                            , downloadError = Just errMsg
                            , autoDownloadUrl = Nothing
                          }
                        , resetTurnstile ()
                        )

        TurnstileToken token ->
            case model.autoDownloadUrl of
                Just pendingUrl ->
                    ( { model
                        | turnstileToken = Just token
                        , turnstileFailed = False
                        , downloadPending = True
                        , downloadError = Nothing
                        , autoDownloadUrl = Nothing
                      }
                    , requestDownloadToken pendingUrl token
                    )

                Nothing ->
                    ( { model
                        | turnstileToken = Just token
                        , turnstileFailed = False
                        , downloadError = Nothing
                      }
                    , Cmd.none
                    )

        TurnstileExpired ->
            ( { model | turnstileToken = Nothing }, Cmd.none )

        TurnstileError errMsg ->
            ( { model
                | turnstileToken = Nothing
                , turnstileFailed = True
                , downloadPending = False
                , autoDownloadUrl = Nothing
                , downloadError = Just errMsg
              }
            , Cmd.none
            )

        PollBuild _ ->
            case ( model.selected, model.buildState ) of
                ( Just device, Building { requestHash } ) ->
                    if String.isEmpty requestHash then
                        ( model, Cmd.none )

                    else
                        ( model, pollBuild device (Set.toList model.features) requestHash )

                _ ->
                    ( model, Cmd.none )

        TickElapsed _ ->
            case model.buildState of
                Requesting secs ->
                    ( { model | buildState = Requesting (secs + 1) }, Cmd.none )

                Building info ->
                    ( { model
                        | buildState =
                            Building { info | elapsedSeconds = info.elapsedSeconds + 1 }
                      }
                    , Cmd.none
                    )

                _ ->
                    ( model, Cmd.none )

        CopyValue target textToCopy ->
            ( { model | copied = Just target }, copyText textToCopy )

        ResetCopied _ ->
            ( { model | copied = Nothing }, Cmd.none )

        OnUrlRequest urlRequest ->
            case urlRequest of
                Browser.Internal url ->
                    if isExternalPath url.path then
                        ( model, Nav.load (Url.toString url) )

                    else if url.path == "/" && url.query == Nothing && toUrl model == "/" then
                        ( resetHomeState model, resetListScrollCmd )

                    else
                        ( model, Nav.pushUrl model.key (Url.toString url) )

                Browser.External href ->
                    ( model, Nav.load href )

        OnUrlChange url ->
            let
                parsed =
                    parseUrl url

                filterChanged =
                    parsed.query /= model.query || parsed.archFilter /= model.archFilter

                deviceChanged =
                    parsed.deviceKey /= selectedDeviceKey model

                featuresChanged =
                    parsed.features /= model.features
            in
            if not filterChanged && not deviceChanged && not featuresChanged then
                ( model, Cmd.none )

            else if isHomeParams parsed && (filterChanged || deviceChanged) then
                ( resetHomeState model, resetListScrollCmd )

            else
                let
                    baseVisible =
                        if filterChanged then
                            pageSize

                        else
                            model.visibleCount
                in
                if not deviceChanged then
                    let
                        nextVisible =
                            case ( model.catalog, model.selected ) of
                                ( Success catalog, Just dev ) ->
                                    visibleCountCovering dev catalog.devices parsed.query parsed.archFilter baseVisible

                                _ ->
                                    baseVisible

                        nextBuildState =
                            if featuresChanged then
                                Idle

                            else
                                model.buildState

                        nextCopied =
                            if featuresChanged then
                                Nothing

                            else
                                model.copied

                        nextModel =
                            { model
                                | query = parsed.query
                                , archFilter = parsed.archFilter
                                , features = parsed.features
                                , visibleCount = nextVisible
                                , buildState = nextBuildState
                                , copied = nextCopied
                            }
                    in
                    ( if featuresChanged then
                        clearDownloadState nextModel

                      else
                        nextModel
                    , Cmd.none
                    )

                else
                    case parsed.deviceKey of
                        Nothing ->
                            ( { model
                                | query = parsed.query
                                , archFilter = parsed.archFilter
                                , features = parsed.features
                                , visibleCount = baseVisible
                              }
                                |> clearSelectionState
                            , Cmd.none
                            )

                        Just newKey ->
                            case model.catalog of
                                Success catalog ->
                                    case findDeviceByKey newKey catalog.devices of
                                        Just dev ->
                                            let
                                                nextVisible =
                                                    visibleCountCovering dev catalog.devices parsed.query parsed.archFilter baseVisible
                                            in
                                            ( { model
                                                | query = parsed.query
                                                , archFilter = parsed.archFilter
                                                , features = parsed.features
                                                , visibleCount = nextVisible
                                              }
                                                |> selectDeviceState dev
                                            , Cmd.batch
                                                [ scrollToDeviceCmd dev
                                                , fetchCachedBuilds dev
                                                ]
                                            )

                                        Nothing ->
                                            ( { model
                                                | query = parsed.query
                                                , archFilter = parsed.archFilter
                                                , features = parsed.features
                                                , visibleCount = baseVisible
                                              }
                                                |> clearSelectionState
                                            , Cmd.none
                                            )

                                _ ->
                                    ( { model
                                        | query = parsed.query
                                        , archFilter = parsed.archFilter
                                        , features = parsed.features
                                        , visibleCount = baseVisible
                                      }
                                        |> clearSelectionState
                                        |> (\m -> { m | pendingDevice = Just newKey })
                                    , Cmd.none
                                    )

        NoOp ->
            ( model, Cmd.none )



-- SUBSCRIPTIONS


subscriptions : Model -> Sub Msg
subscriptions model =
    let
        pollSub =
            case model.buildState of
                Building _ ->
                    Time.every pollIntervalMs PollBuild

                _ ->
                    Sub.none

        elapsedSub =
            case model.buildState of
                Requesting _ ->
                    Time.every elapsedIntervalMs TickElapsed

                Building _ ->
                    Time.every elapsedIntervalMs TickElapsed

                _ ->
                    Sub.none

        copiedSub =
            if model.copied /= Nothing then
                Time.every copiedResetMs ResetCopied

            else
                Sub.none

        turnstileSubs =
            Sub.batch
                [ turnstileToken TurnstileToken
                , turnstileExpired (\_ -> TurnstileExpired)
                , turnstileError TurnstileError
                ]
    in
    Sub.batch [ pollSub, elapsedSub, copiedSub, turnstileSubs ]



-- HTTP & DECODERS


fetchCatalog : Cmd Msg
fetchCatalog =
    Http.get
        { url = "/api/devices"
        , expect = Http.expectJson (RemoteData.fromResult >> GotCatalog) catalogDecoder
        }


fetchCachedBuilds : Device -> Cmd Msg
fetchCachedBuilds device =
    let
        url =
            "/api/cached?target="
                ++ Url.percentEncode device.target
                ++ "&profile="
                ++ Url.percentEncode device.id
    in
    Http.get
        { url = url
        , expect =
            Http.expectJson
                (RemoteData.fromResult >> GotCachedBuilds (deviceKey device))
                cachedBuildsDecoder
        }


startBuild : Device -> List String -> Cmd Msg
startBuild device features =
    Http.post
        { url = "/api/build"
        , body =
            Http.jsonBody
                (Encode.object
                    [ ( "target", Encode.string device.target )
                    , ( "profile", Encode.string device.id )
                    , ( "features", Encode.list Encode.string features )
                    ]
                )
        , expect = expectJsonWithError (GotBuildResponse (deviceKey device) features) buildResponseDecoder
        }


requestDownloadToken : String -> String -> Cmd Msg
requestDownloadToken downloadUrl token =
    Http.post
        { url = "/api/download-token"
        , body =
            Http.jsonBody
                (Encode.object
                    [ ( "download_url", Encode.string downloadUrl )
                    , ( "turnstile_token", Encode.string token )
                    ]
                )
        , expect =
            expectJsonWithError
                (GotDownloadToken downloadUrl)
                (Decode.field "url" Decode.string)
        }


pollBuild : Device -> List String -> String -> Cmd Msg
pollBuild device features hash =
    let
        featuresQuery =
            if List.isEmpty features then
                ""

            else
                "&features=" ++ Url.percentEncode (String.join "," features)

        url =
            "/api/build/"
                ++ hash
                ++ "?target="
                ++ Url.percentEncode device.target
                ++ "&profile="
                ++ Url.percentEncode device.id
                ++ featuresQuery
    in
    Http.get
        { url = url
        , expect = expectJsonWithError (GotBuildResponse (deviceKey device) features) buildResponseDecoder
        }


httpErrorToString : Http.Error -> String
httpErrorToString err =
    case err of
        Http.BadUrl url ->
            "Invalid request URL: " ++ url

        Http.Timeout ->
            "Request timed out. Please try again."

        Http.NetworkError ->
            "Network error. Check your connection and try again."

        Http.BadStatus code ->
            "Request failed (HTTP " ++ String.fromInt code ++ ")"

        Http.BadBody msg ->
            "Unexpected server response: " ++ msg


expectJsonWithError : (Result String a -> msg) -> Decoder a -> Http.Expect msg
expectJsonWithError toMsg decoder =
    Http.expectStringResponse toMsg <|
        \response ->
            case response of
                Http.BadUrl_ url ->
                    Err ("Invalid request URL: " ++ url)

                Http.Timeout_ ->
                    Err "Request timed out. Please try again."

                Http.NetworkError_ ->
                    Err "Network error. Check your connection and try again."

                Http.BadStatus_ metadata body ->
                    case Decode.decodeString errorMessageDecoder body of
                        Ok errMsg ->
                            Err errMsg

                        Err _ ->
                            Err ("Request failed (HTTP " ++ String.fromInt metadata.statusCode ++ ")")

                Http.GoodStatus_ _ body ->
                    case Decode.decodeString decoder body of
                        Ok value ->
                            Ok value

                        Err err ->
                            Err ("Unexpected server response: " ++ Decode.errorToString err)


errorMessageDecoder : Decoder String
errorMessageDecoder =
    Decode.field "error" Decode.string


nonEmptyMaybe : Maybe String -> Maybe String
nonEmptyMaybe maybeStr =
    case maybeStr of
        Just s ->
            let
                trimmed =
                    String.trim s
            in
            if String.isEmpty trimmed then
                Nothing

            else
                Just trimmed

        Nothing ->
            Nothing


catalogDecoder : Decoder Catalog
catalogDecoder =
    Decode.map5 Catalog
        (Decode.field "release" Decode.string)
        (Decode.field "count" Decode.int)
        (Decode.field "feed_arches" (Decode.list Decode.string))
        (Decode.oneOf
            [ Decode.field "turnstile_site_key" (Decode.nullable Decode.string)
                |> Decode.map nonEmptyMaybe
            , Decode.succeed Nothing
            ]
        )
        (Decode.field "devices" (Decode.list deviceDecoder))


deviceDecoder : Decoder Device
deviceDecoder =
    Decode.map7 Device
        (Decode.field "id" Decode.string)
        (Decode.field "target" Decode.string)
        (Decode.field "arch" Decode.string)
        (Decode.field "openwrt_arch" Decode.string)
        (Decode.field "vendor" Decode.string)
        (Decode.field "model" Decode.string)
        (Decode.field "title" Decode.string)


cachedBuildsDecoder : Decoder (List CachedBuild)
cachedBuildsDecoder =
    Decode.field "cached" (Decode.list cachedBuildDecoder)


cachedBuildDecoder : Decoder CachedBuild
cachedBuildDecoder =
    Decode.map8 CachedBuild
        (Decode.oneOf [ Decode.field "features" (Decode.list Decode.string), Decode.succeed [] ])
        (Decode.field "download_url" Decode.string)
        (Decode.maybe (Decode.field "bundle_url" Decode.string))
        (Decode.field "filename" Decode.string)
        (Decode.field "sha256" Decode.string)
        (Decode.field "size" Decode.int)
        (Decode.field "stock_openwrt_url" Decode.string)
        (Decode.oneOf [ Decode.field "built_at" Decode.string, Decode.succeed "" ])


buildResponseDecoder : Decoder BuildResponse
buildResponseDecoder =
    Decode.field "status" Decode.string
        |> Decode.andThen
            (\status ->
                case status of
                    "ready" ->
                        Decode.map BuildReady buildResultDecoder

                    "building" ->
                        Decode.map4
                            (\hash detail imagebuilderStatus queuePosition ->
                                BuildBuilding
                                    { requestHash = hash
                                    , detail = detail
                                    , imagebuilderStatus = nonEmptyMaybe imagebuilderStatus
                                    , queuePosition = queuePosition
                                    }
                            )
                            (Decode.field "request_hash" Decode.string)
                            (Decode.oneOf
                                [ Decode.field "detail" Decode.string
                                , Decode.succeed "Building sysupgrade image…"
                                ]
                            )
                            (Decode.maybe (Decode.field "imagebuilder_status" Decode.string))
                            (Decode.maybe (Decode.field "queue_position" Decode.int))

                    other ->
                        Decode.fail ("Unknown build status: " ++ other)
            )


buildResultDecoder : Decoder BuildResult
buildResultDecoder =
    Decode.map8 BuildResult
        (Decode.oneOf [ Decode.field "cached" Decode.bool, Decode.succeed False ])
        (Decode.field "download_url" Decode.string)
        (Decode.maybe (Decode.field "bundle_url" Decode.string))
        (Decode.field "filename" Decode.string)
        (Decode.field "sha256" Decode.string)
        (Decode.field "size" Decode.int)
        (Decode.field "stock_openwrt_url" Decode.string)
        (Decode.oneOf [ Decode.field "built_at" Decode.string, Decode.succeed "" ])



-- FILTERING & FORMATTING


filterDevices : String -> Maybe String -> List Device -> List Device
filterDevices query archFilter devices =
    let
        tokens =
            query
                |> String.trim
                |> String.toLower
                |> String.words

        matchesArch device =
            case archFilter of
                Nothing ->
                    True

                Just arch ->
                    device.arch == arch

        matchesQuery device =
            if List.isEmpty tokens then
                True

            else
                let
                    haystack =
                        String.toLower
                            (device.vendor
                                ++ " "
                                ++ device.model
                                ++ " "
                                ++ device.title
                                ++ " "
                                ++ device.target
                                ++ " "
                                ++ device.id
                                ++ " "
                                ++ device.arch
                                ++ " "
                                ++ device.openwrtArch
                            )
                in
                List.all (\tok -> String.contains tok haystack) tokens
    in
    List.filter (\d -> matchesArch d && matchesQuery d) devices


stockUrlFor : String -> Device -> String
stockUrlFor release device =
    "https://downloads.openwrt.org/releases/" ++ release ++ "/targets/" ++ device.target ++ "/"


formatBytes : Int -> String
formatBytes bytes =
    let
        mb =
            toFloat bytes / (1024 * 1024)

        kb =
            toFloat bytes / 1024
    in
    if mb >= 1 then
        formatOneDecimal mb ++ " MB"

    else if kb >= 1 then
        String.fromInt (round kb) ++ " KB"

    else
        String.fromInt bytes ++ " B"


formatOneDecimal : Float -> String
formatOneDecimal n =
    let
        tenths =
            round (n * 10)

        whole =
            tenths // 10

        frac =
            modBy 10 tenths
    in
    String.fromInt whole ++ "." ++ String.fromInt frac


formatBuiltAt : String -> String
formatBuiltAt raw =
    if String.length raw >= 16 && String.contains "T" raw then
        String.slice 0 16 raw
            |> String.replace "T" " "
            |> (\s -> s ++ " UTC")

    else
        raw


formatElapsed : Int -> String
formatElapsed totalSeconds =
    if totalSeconds < 60 then
        String.fromInt totalSeconds ++ "s"

    else
        let
            mins =
                totalSeconds // 60

            secs =
                modBy 60 totalSeconds

            secsStr =
                if secs < 10 then
                    "0" ++ String.fromInt secs

                else
                    String.fromInt secs
        in
        String.fromInt mins ++ "m " ++ secsStr ++ "s"


variantLabel : List String -> String
variantLabel features =
    let
        featureSet =
            Set.fromList features

        labels =
            featureOptions
                |> List.filter (\opt -> Set.member opt.id featureSet)
                |> List.map .shortLabel
    in
    if List.isEmpty labels then
        "Base"

    else
        String.join " + " labels



-- VIEW


view : Model -> Browser.Document Msg
view model =
    { title =
        case model.selected of
            Just device ->
                device.title ++ " — Headwires"

            Nothing ->
                "Headwires"
    , body =
        [ div [ class "page" ]
            [ viewHeader model.catalog
            , main_ [ class "main" ]
                [ viewControls model
                , viewSelectedBar model
                , viewCatalog model
                , viewInstructions model
                ]
            ]
        ]
    }


viewHeader : WebData Catalog -> Html Msg
viewHeader catalogState =
    let
        metaText =
            case catalogState of
                NotAsked ->
                    "OpenWrt 25.12.6"

                Loading ->
                    "OpenWrt 25.12.6 · loading…"

                Success catalog ->
                    "OpenWrt " ++ catalog.release ++ " · " ++ String.fromInt catalog.count ++ " devices"

                Failure _ ->
                    "OpenWrt 25.12.6"
    in
    header [ class "header" ]
        [ h1 [ class "wordmark" ]
            [ a [ href "/", class "brand-link" ] [ text "Headwires" ] ]
        , span [ class "header-meta mono" ] [ text metaText ]
        ]


viewControls : Model -> Html Msg
viewControls model =
    section [ class "controls", attribute "aria-label" "Filter routers" ]
        [ input
            [ class "search-input"
            , type_ "search"
            , placeholder "Search router by vendor, model, or target…"
            , value model.query
            , onInput QueryChanged
            , attribute "autocomplete" "off"
            , attribute "aria-label" "Search router by vendor, model, or target"
            ]
            []
        , nav [ class "arch-nav", attribute "aria-label" "Filter by architecture" ]
            (viewArchLink "All" Nothing model.archFilter
                :: List.map (\a -> viewArchLink a (Just a) model.archFilter) arches
            )
        ]


viewArchLink : String -> Maybe String -> Maybe String -> Html Msg
viewArchLink label value_ current =
    button
        [ type_ "button"
        , classList
            [ ( "arch-link", True )
            , ( "mono", value_ /= Nothing )
            , ( "active", value_ == current )
            ]
        , onClick (ArchSelected value_)
        ]
        [ text label ]


viewLoadingLine : Html Msg
viewLoadingLine =
    div [ class "loading-line", attribute "aria-hidden" "true" ] []


viewDetailRow : String -> List (Html Msg) -> Html Msg
viewDetailRow label content =
    div [ class "detail-row" ]
        [ span [ class "detail-key mono" ] [ text label ]
        , div [ class "detail-val" ] content
        ]


viewDetailRowTop : String -> List (Html Msg) -> Html Msg
viewDetailRowTop label content =
    div [ class "detail-row detail-row-top" ]
        [ span [ class "detail-key mono" ] [ text label ]
        , div [ class "detail-val" ] content
        ]


viewSelectedBar : Model -> Html Msg
viewSelectedBar model =
    case model.selected of
        Nothing ->
            text ""

        Just device ->
            let
                release =
                    case model.catalog of
                        Success c ->
                            c.release

                        _ ->
                            "25.12.6"

                readyResult =
                    activeReadyResult model

                stockUrl =
                    case readyResult of
                        Just res ->
                            res.stockOpenwrtUrl

                        Nothing ->
                            stockUrlFor release device

                cachedRow =
                    case model.cachedBuilds of
                        Success ((_ :: _) as list) ->
                            viewDetailRow "Cached"
                                [ viewCachedVariants model.features list ]

                        _ ->
                            text ""
            in
            section [ class "selected-bar", Html.Attributes.id "selected-device", attribute "aria-live" "polite" ]
                [ div [ class "selected-top" ]
                    [ div [ class "selected-identity" ]
                        [ h2 [ class "selected-title" ] [ text device.title ]
                        , div [ class "selected-meta mono" ]
                            [ text (device.target ++ " · " ++ device.arch) ]
                        ]
                    , div [ class "selected-links" ]
                        [ a
                            [ class "text-link"
                            , href stockUrl
                            , target "_blank"
                            , rel "noopener noreferrer"
                            ]
                            [ text "Stock OpenWrt ↗" ]
                        , button
                            [ type_ "button"
                            , class "text-link muted-link"
                            , onClick ClearSelection
                            , attribute "aria-label" "Close selected router"
                            ]
                            [ text "Close" ]
                        ]
                    ]
                , div [ class "detail-rows" ]
                    (viewDetailRow "Features" [ viewFeatureToggles model.features ]
                        :: cachedRow
                        :: viewBuildRows model readyResult
                    )
                ]


viewFeatureToggles : Set String -> Html Msg
viewFeatureToggles activeFeatures =
    div
        [ class "feature-row"
        , attribute "role" "group"
        , attribute "aria-label" "Optional appliance features"
        ]
        (List.map (viewFeatureToggle activeFeatures) featureOptions)


viewFeatureToggle : Set String -> FeatureOption -> Html Msg
viewFeatureToggle activeFeatures option =
    let
        isEnabled =
            Set.member option.id activeFeatures
    in
    button
        [ type_ "button"
        , classList
            [ ( "feature-toggle", True )
            , ( "active", isEnabled )
            ]
        , attribute "role" "checkbox"
        , attribute "aria-checked"
            (if isEnabled then
                "true"

             else
                "false"
            )
        , onClick (ToggleFeature option.id)
        ]
        [ span [ class "feature-check mono" ]
            [ text
                (if isEnabled then
                    "[x]"

                 else
                    "[ ]"
                )
            ]
        , span [ class "feature-label" ] [ text option.label ]
        ]


viewCachedVariants : Set String -> List CachedBuild -> Html Msg
viewCachedVariants activeFeatures cachedList =
    let
        activeList =
            Set.toList activeFeatures

        viewItem entry =
            let
                isActive =
                    List.sort entry.features == activeList
            in
            button
                [ type_ "button"
                , classList
                    [ ( "cached-variant-link", True )
                    , ( "active", isActive )
                    ]
                , onClick (SelectCachedVariant entry.features)
                ]
                [ text (variantLabel entry.features) ]
    in
    div [ class "cached-variants" ]
        (cachedList
            |> List.map viewItem
            |> List.intersperse (span [ class "cached-sep mono", attribute "aria-hidden" "true" ] [ text "·" ])
        )


verifyCommand : String -> String
verifyCommand filename =
    "curl -fsSLO https://headwires.net/cosign.pub && cosign verify-blob --key cosign.pub --bundle "
        ++ filename
        ++ ".sigstore.json "
        ++ filename


stripTrailingEllipsis : String -> String
stripTrailingEllipsis raw =
    if String.endsWith "..." raw then
        stripTrailingEllipsis (String.dropRight 3 raw |> String.trimRight)

    else if String.endsWith "…" raw then
        stripTrailingEllipsis (String.dropRight 1 raw |> String.trimRight)

    else
        raw


viewBuildProgress :
    { label : String
    , step : Int
    , percent : Int
    , detail : Maybe String
    , elapsedSeconds : Int
    }
    -> Html Msg
viewBuildProgress info =
    div [ class "build-progress" ]
        [ div [ class "status-line" ]
            [ span [ class "status-headline" ]
                [ span [ class "status-text" ] [ text info.label ]
                , span [ class "stage-counter mono" ]
                    [ text ("· Step " ++ String.fromInt info.step ++ " of 5") ]
                ]
            , if info.elapsedSeconds > 0 then
                span [ class "elapsed-text mono" ] [ text (formatElapsed info.elapsedSeconds) ]

              else
                text ""
            ]
        , div
            [ class "progress-track"
            , attribute "role" "progressbar"
            , attribute "aria-valuemin" "0"
            , attribute "aria-valuemax" "100"
            , attribute "aria-valuenow" (String.fromInt info.percent)
            , attribute "aria-label" info.label
            ]
            [ div
                [ class "progress-fill"
                , style "width" (String.fromInt info.percent ++ "%")
                ]
                []
            ]
        , viewStageStepper info.step
        , div [ class "build-meta-lines" ]
            [ case info.detail of
                Just detailText ->
                    p [ class "build-detail mono" ] [ text detailText ]

                Nothing ->
                    text ""
            , p [ class "build-hint" ]
                [ text "Typically 30–90s; cached builds are instant." ]
            ]
        ]


viewStageStepper : Int -> Html Msg
viewStageStepper currentStep =
    let
        viewStep ( stepNum, stepLabel ) =
            let
                stateClass =
                    if stepNum < currentStep then
                        "is-done"

                    else if stepNum == currentStep then
                        "is-active"

                    else
                        "is-pending"

                attrs =
                    if stepNum == currentStep then
                        [ class ("stage-step mono " ++ stateClass)
                        , attribute "aria-current" "step"
                        ]

                    else
                        [ class ("stage-step mono " ++ stateClass) ]
            in
            li attrs
                [ span [ class "stage-dot", attribute "aria-hidden" "true" ] []
                , span [ class "stage-label" ] [ text stepLabel ]
                ]
    in
    ol [ class "stage-stepper", attribute "aria-label" "Build stages" ]
        (buildStages
            |> List.map viewStep
            |> List.intersperse (li [ class "stage-sep mono", attribute "aria-hidden" "true" ] [ text "→" ])
        )


viewBuildRows : Model -> Maybe BuildResult -> List (Html Msg)
viewBuildRows model maybeReady =
    case maybeReady of
        Just res ->
            let
                builtAtStr =
                    formatBuiltAt res.builtAt

                metaParts =
                    List.filter (not << String.isEmpty)
                        [ formatBytes res.size
                        , builtAtStr
                        ]

                cmd =
                    verifyCommand res.filename
            in
            [ viewDetailRow "Image"
                [ div [ class "download-row" ]
                    [ button
                        [ type_ "button"
                        , class "link-btn download-btn"
                        , disabled model.downloadPending
                        , onClick (RequestDownload res.downloadUrl)
                        ]
                        [ text
                            (if model.downloadPending then
                                "Preparing download…"

                             else
                                "Download " ++ res.filename
                            )
                        ]
                    , span [ class "download-meta mono" ]
                        [ text (String.join " · " metaParts)
                        , if res.cached then
                            span [ class "cached-tag" ] [ text " · cached" ]

                          else
                            text ""
                        ]
                    , case res.bundleUrl of
                        Just bundleUrl ->
                            span [ class "sig-links" ]
                                [ a
                                    [ class "text-link muted-link"
                                    , href bundleUrl
                                    , download (res.filename ++ ".sigstore.json")
                                    ]
                                    [ text "Signature (.sigstore.json)" ]
                                , span [ class "cached-sep mono", attribute "aria-hidden" "true" ] [ text "·" ]
                                , a
                                    [ class "text-link muted-link"
                                    , href "/cosign.pub"
                                    , target "_blank"
                                    , rel "noopener noreferrer"
                                    ]
                                    [ text "Public key" ]
                                ]

                        Nothing ->
                            text ""
                    ]
                , case getTurnstileSiteKey model of
                    Just _ ->
                        div [ Html.Attributes.id "turnstile-slot", class "turnstile-slot" ] []

                    Nothing ->
                        text ""
                , case model.downloadError of
                    Just err ->
                        p [ class "error-text download-error", attribute "role" "alert" ] [ text err ]

                    Nothing ->
                        text ""
                ]
            , viewDetailRow "SHA-256"
                [ div [ class "sha-row" ]
                    [ code [ class "sha-value mono" ] [ text res.sha256 ]
                    , button
                        [ type_ "button"
                        , class "copy-link"
                        , onClick (CopyValue CopiedSha256 res.sha256)
                        ]
                        [ text
                            (if model.copied == Just CopiedSha256 then
                                "Copied"

                             else
                                "Copy"
                            )
                        ]
                    ]
                ]
            ]
                ++ (case res.bundleUrl of
                        Just _ ->
                            [ viewDetailRowTop "Verify"
                                [ button
                                    [ type_ "button"
                                    , classList
                                        [ ( "cmd-block", True )
                                        , ( "mono", True )
                                        , ( "is-copied", model.copied == Just CopiedVerify )
                                        ]
                                    , Html.Attributes.title "Click to copy verification command"
                                    , onClick (CopyValue CopiedVerify cmd)
                                    ]
                                    [ span [ class "cmd-text" ] [ text cmd ]
                                    , span [ class "cmd-copy" ]
                                        [ text
                                            (if model.copied == Just CopiedVerify then
                                                "Copied"

                                             else
                                                "Copy"
                                            )
                                        ]
                                    ]
                                ]
                            ]

                        Nothing ->
                            []
                   )

        Nothing ->
            case model.buildState of
                Idle ->
                    case model.cachedBuilds of
                        Loading ->
                            [ viewDetailRow "Status"
                                [ div [ class "loading-block" ]
                                    [ span [ class "loading-label" ] [ text "Checking cached builds…" ]
                                    , viewLoadingLine
                                    ]
                                ]
                            ]

                        _ ->
                            [ viewDetailRow "Image"
                                [ button
                                    [ type_ "button"
                                    , class "action-btn"
                                    , onClick StartBuild
                                    ]
                                    [ text "Build sysupgrade image →" ]
                                ]
                            ]

                Requesting secs ->
                    [ viewDetailRow "Status"
                        [ viewBuildProgress
                            { label = "Requesting build"
                            , step = 1
                            , percent = 12
                            , detail = Nothing
                            , elapsedSeconds = secs
                            }
                        ]
                    ]

                Building { detail, imagebuilderStatus, queuePosition, elapsedSeconds } ->
                    let
                        stage =
                            buildStageForStatus imagebuilderStatus

                        label =
                            if stage.step == 1 then
                                case queuePosition of
                                    Just n ->
                                        if n > 0 then
                                            "Queued (#" ++ String.fromInt n ++ " in queue)"

                                        else
                                            stage.label

                                    Nothing ->
                                        stage.label

                            else
                                stage.label

                        normalizeDetail s =
                            s
                                |> String.trim
                                |> String.toLower
                                |> stripTrailingEllipsis

                        trimmedDetail =
                            String.trim detail

                        normDetail =
                            normalizeDetail trimmedDetail

                        isRedundantDetail =
                            String.isEmpty trimmedDetail
                                || normDetail
                                == normalizeDetail label
                                || normDetail
                                == normalizeDetail stage.label
                                || (Maybe.map (String.trim >> String.toLower) imagebuilderStatus == Just normDetail)
                                || (stage.step == 1 && (normDetail == "queued" || normDetail == "queued on openwrt attended sysupgrade"))

                        effectiveDetail =
                            if isRedundantDetail then
                                stage.defaultDetail

                            else
                                Just trimmedDetail
                    in
                    [ viewDetailRow "Status"
                        [ viewBuildProgress
                            { label = label
                            , step = stage.step
                            , percent = stage.percent
                            , detail = effectiveDetail
                            , elapsedSeconds = elapsedSeconds
                            }
                        ]
                    ]

                BuildFailed err ->
                    [ viewDetailRow "Status"
                        [ div [ class "build-error-wrap" ]
                            [ p [ class "error-text", attribute "role" "alert" ] [ text err ]
                            , div [ class "build-retry" ]
                                [ button
                                    [ type_ "button"
                                    , class "action-btn"
                                    , onClick StartBuild
                                    ]
                                    [ text "Build sysupgrade image →" ]
                                ]
                            ]
                        ]
                    ]

                Ready _ ->
                    []


viewCatalog : Model -> Html Msg
viewCatalog model =
    case model.catalog of
        NotAsked ->
            div [ class "device-section" ] []

        Loading ->
            div [ class "device-section catalog-loading" ]
                [ viewLoadingLine
                , p [ class "list-status" ] [ text "Loading supported devices…" ]
                ]

        Failure err ->
            div [ class "device-section" ]
                [ p [ class "error-text list-error", attribute "role" "alert" ]
                    [ text (httpErrorToString err) ]
                ]

        Success catalog ->
            let
                filtered =
                    filterDevices model.query model.archFilter catalog.devices

                total =
                    List.length filtered

                visible =
                    List.take model.visibleCount filtered

                remaining =
                    total - List.length visible
            in
            if total == 0 then
                div [ class "device-section" ]
                    [ p [ class "list-status" ] [ text "No routers match your filter." ] ]

            else
                section [ class "device-section", attribute "aria-label" "Supported routers" ]
                    [ div
                        [ class "device-list"
                        , Html.Attributes.id "device-list"
                        , attribute "role" "listbox"
                        , onListScroll
                        ]
                        (List.map (viewDeviceRow model.selected) visible
                            ++ (if remaining > 0 then
                                    [ div [ class "list-more mono" ]
                                        [ text ("Showing " ++ String.fromInt (List.length visible) ++ " of " ++ String.fromInt total ++ " · scroll for more") ]
                                    ]

                                else
                                    []
                               )
                        )
                    ]


viewDeviceRow : Maybe Device -> Device -> Html Msg
viewDeviceRow selected device =
    let
        isActive =
            isSelectedKey (deviceKey device) selected
    in
    button
        [ type_ "button"
        , Html.Attributes.id (deviceRowId device)
        , classList
            [ ( "device-row", True )
            , ( "active", isActive )
            ]
        , attribute "role" "option"
        , attribute "aria-selected"
            (if isActive then
                "true"

             else
                "false"
            )
        , onClick (DeviceSelected device)
        ]
        [ span [ class "device-left" ]
            [ span [ class "device-model" ] [ text device.model ]
            , span [ class "device-vendor" ] [ text device.vendor ]
            ]
        , span [ class "device-right mono" ]
            [ span [ class "device-target" ] [ text device.target ]
            , span [ class "device-arch" ] [ text device.arch ]
            ]
        ]


viewInstructions : Model -> Html Msg
viewInstructions model =
    let
        cliFilename =
            case activeReadyResult model of
                Just res ->
                    res.filename

                Nothing ->
                    "headwires-...-sysupgrade.bin"
    in
    section [ class "instructions", attribute "aria-labelledby" "flashing-heading" ]
        [ h2 [ class "section-heading", Html.Attributes.id "flashing-heading" ] [ text "Flashing" ]
        , div [ class "instructions-grid" ]
            [ div [ class "instructions-group" ]
                [ h3 [ class "sub-heading" ] [ text "OpenWrt LuCI" ]
                , ol [ class "steps" ]
                    [ li []
                        [ text "Open "
                        , strong [] [ text "System → Backup / Flash Firmware → Flash image…" ]
                        , text " and select the downloaded sysupgrade image."
                        ]
                    , li []
                        [ text "Uncheck "
                        , strong [] [ text "Keep settings" ]
                        , text "."
                        ]
                    , li []
                        [ text "Verify the SHA-256 checksum matches above, then continue and wait for the router to reboot." ]
                    ]
                ]
            , div [ class "instructions-group" ]
                [ h3 [ class "sub-heading" ] [ text "OpenWrt CLI" ]
                , ol [ class "steps" ]
                    [ li []
                        [ text "Copy the image to "
                        , code [ class "mono" ] [ text "/tmp" ]
                        , text " on the router and verify its SHA-256 checksum."
                        ]
                    , li []
                        [ text "Flash without preserving configuration: "
                        , code [ class "mono inline-cmd" ] [ text ("sysupgrade -n /tmp/" ++ cliFilename) ]
                        ]
                    ]
                ]
            ]
        , p [ class "verify-note" ]
            [ strong [] [ text "Verify: " ]
            , code [ class "mono inline-cmd" ]
                [ text ("cosign verify-blob --key cosign.pub --bundle " ++ cliFilename ++ ".sigstore.json " ++ cliFilename) ]
            , text " ("
            , a
                [ class "text-link muted-link"
                , href "/cosign.pub"
                , target "_blank"
                , rel "noopener noreferrer"
                ]
                [ text "cosign.pub" ]
            , text ")"
            ]
        , p [ class "revert-note" ]
            [ span []
                [ text "To revert to stock OpenWrt, download the upstream image from the device's "
                , strong [] [ text "Stock OpenWrt ↗" ]
                , text " link."
                ]
            , a
                [ class "text-link muted-link mono license-link"
                , href "https://github.com/ananthb/headwires/blob/main/LICENSE"
                , target "_blank"
                , rel "noopener noreferrer"
                ]
                [ text "GPL-2.0-only" ]
            ]
        ]
