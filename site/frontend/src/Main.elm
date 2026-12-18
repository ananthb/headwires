port module Main exposing (main)

import Browser
import Browser.Dom as Dom
import Browser.Navigation as Nav
import Dict exposing (Dict)
import Html exposing (Html, a, button, code, div, h1, h2, h3, header, input, li, main_, nav, ol, p, section, span, strong, text)
import Html.Attributes exposing (attribute, class, classList, download, href, placeholder, rel, target, type_, value)
import Html.Events exposing (onClick, onInput)
import Http
import Json.Decode as Decode exposing (Decoder)
import Json.Encode as Encode
import Process
import Set exposing (Set)
import Task
import Time
import Url
import Url.Builder as Builder
import Url.Parser as Parser exposing ((</>), (<?>))
import Url.Parser.Query as Query


port copyText : String -> Cmd msg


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
    15


pollIntervalMs : Float
pollIntervalMs =
    2500


copiedResetMs : Float
copiedResetMs =
    2000


arches : List String
arches =
    [ "aarch64", "armv7", "x86_64" ]


type alias FeatureOption =
    { id : String
    , label : String
    }


featureOptions : List FeatureOption
featureOptions =
    [ { id = "tailscale", label = "Tailscale" }
    , { id = "multiwan", label = "Multi-WAN / 5G" }
    , { id = "doh", label = "DoH DNS" }
    ]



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
    , devices : List Device
    }


type CatalogState
    = LoadingCatalog
    | CatalogLoaded Catalog
    | CatalogFailed String


type alias BuildResult =
    { cached : Bool
    , downloadUrl : String
    , filename : String
    , sha256 : String
    , size : Int
    , stockOpenwrtUrl : String
    , builtAt : String
    }


type BuildResponse
    = BuildReady BuildResult
    | BuildBuilding { requestHash : String, detail : String }


type BuildState
    = Idle
    | Requesting
    | Building { requestHash : String, detail : String }
    | Ready BuildResult
    | BuildFailed String


type alias DeviceKey =
    ( String, String )


type alias Model =
    { key : Nav.Key
    , catalog : CatalogState
    , query : String
    , archFilter : Maybe String
    , visibleCount : Int
    , selected : Maybe Device
    , pendingDevice : Maybe DeviceKey
    , features : Set String
    , buildState : BuildState
    , copied : Bool
    }


init : () -> Url.Url -> Nav.Key -> ( Model, Cmd Msg )
init _ url key =
    let
        parsed =
            parseUrl url
    in
    ( { key = key
      , catalog = LoadingCatalog
      , query = parsed.query
      , archFilter = parsed.archFilter
      , visibleCount = pageSize
      , selected = Nothing
      , pendingDevice = parsed.deviceKey
      , features = Set.empty
      , buildState = Idle
      , copied = False
      }
    , fetchCatalog
    )



-- MSG


type Msg
    = GotCatalog (Result String Catalog)
    | QueryChanged String
    | ArchSelected (Maybe String)
    | ShowMore
    | DeviceSelected Device
    | ClearSelection
    | ToggleFeature String
    | StartBuild
    | GotBuildResponse DeviceKey (List String) (Result String BuildResponse)
    | PollBuild Time.Posix
    | CopySha256 String
    | ResetCopied Time.Posix
    | OnUrlRequest Browser.UrlRequest
    | OnUrlChange Url.Url
    | ScrolledToSelected Int (Result Dom.Error ())



-- URL CODEC


type alias UrlParams =
    { query : String
    , archFilter : Maybe String
    , deviceKey : Maybe DeviceKey
    }


archDict : Dict String String
archDict =
    arches
        |> List.map (\a -> ( a, a ))
        |> Dict.fromList


queryParamsParser : Query.Parser ( String, Maybe String )
queryParamsParser =
    Query.map2
        (\maybeQ maybeArch ->
            ( Maybe.withDefault "" maybeQ, maybeArch )
        )
        (Query.string "q")
        (Query.enum "arch" archDict)


deviceRouteParser : Parser.Parser (DeviceKey -> a) a
deviceRouteParser =
    Parser.map
        (\t1 t2 devId -> ( t1 ++ "/" ++ t2, devId ))
        (Parser.s "device" </> Parser.string </> Parser.string </> Parser.string)


routeParser : Parser.Parser (UrlParams -> a) a
routeParser =
    Parser.oneOf
        [ Parser.map
            (\( query, archFilter ) ->
                { query = query
                , archFilter = archFilter
                , deviceKey = Nothing
                }
            )
            (Parser.top <?> queryParamsParser)
        , Parser.map
            (\key ( query, archFilter ) ->
                { query = query
                , archFilter = archFilter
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
        queryParams =
            List.filterMap identity
                [ if String.isEmpty model.query then
                    Nothing

                  else
                    Just (Builder.string "q" model.query)
                , Maybe.map (Builder.string "arch") model.archFilter
                ]
    in
    case selectedDeviceKey model of
        Just ( targetPath, deviceId ) ->
            case String.split "/" targetPath of
                [ t1, t2 ] ->
                    Builder.absolute [ "device", t1, t2, deviceId ] queryParams

                _ ->
                    Builder.absolute [] queryParams

        Nothing ->
            Builder.absolute [] queryParams


isExternalPath : String -> Bool
isExternalPath path =
    String.startsWith "/downloads/" path || String.startsWith "/api/" path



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


scrollToSelectedTask : Task.Task Dom.Error ()
scrollToSelectedTask =
    Dom.getElement "selected-device"
        |> Task.andThen (\el -> Dom.setViewport 0 (max 0 (el.element.y - 24)))


scrollToSelectedCmd : Int -> Cmd Msg
scrollToSelectedCmd retriesLeft =
    scrollToSelectedTask
        |> Task.attempt (ScrolledToSelected retriesLeft)


clearSelectionState : Model -> Model
clearSelectionState model =
    { model
        | selected = Nothing
        , pendingDevice = Nothing
        , buildState = Idle
        , copied = False
    }


selectDeviceState : Device -> Model -> Model
selectDeviceState device model =
    { model
        | selected = Just device
        , pendingDevice = Nothing
        , buildState = Idle
        , copied = False
    }


update : Msg -> Model -> ( Model, Cmd Msg )
update msg model =
    case msg of
        GotCatalog (Ok catalog) ->
            case model.pendingDevice of
                Nothing ->
                    ( { model | catalog = CatalogLoaded catalog }, Cmd.none )

                Just key ->
                    case findDeviceByKey key catalog.devices of
                        Nothing ->
                            ( { model
                                | catalog = CatalogLoaded catalog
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
                                | catalog = CatalogLoaded catalog
                                , selected = Just dev
                                , pendingDevice = Nothing
                                , visibleCount = nextVisible
                              }
                            , scrollToSelectedCmd 3
                            )

        GotCatalog (Err err) ->
            ( { model | catalog = CatalogFailed err }, Cmd.none )

        QueryChanged q ->
            let
                nextModel =
                    { model | query = q, visibleCount = pageSize }
            in
            ( nextModel
            , Nav.replaceUrl model.key (toUrl nextModel)
            )

        ArchSelected maybeArch ->
            if maybeArch == model.archFilter then
                ( model, Cmd.none )

            else
                let
                    nextModel =
                        { model | archFilter = maybeArch, visibleCount = pageSize }
                in
                ( nextModel
                , Nav.pushUrl model.key (toUrl nextModel)
                )

        ShowMore ->
            ( { model | visibleCount = model.visibleCount + pageSize }, Cmd.none )

        DeviceSelected device ->
            let
                nextModel =
                    if isSelectedKey (deviceKey device) model.selected then
                        clearSelectionState model

                    else
                        selectDeviceState device model
            in
            ( nextModel
            , Nav.pushUrl model.key (toUrl nextModel)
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
            in
            ( { model
                | features = nextFeatures
                , buildState = Idle
                , copied = False
              }
            , Cmd.none
            )

        StartBuild ->
            case model.selected of
                Nothing ->
                    ( model, Cmd.none )

                Just device ->
                    ( { model | buildState = Requesting, copied = False }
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

                    _ ->
                        case result of
                            Ok (BuildReady buildResult) ->
                                ( { model | buildState = Ready buildResult }, Cmd.none )

                            Ok (BuildBuilding info) ->
                                ( { model | buildState = Building info }, Cmd.none )

                            Err err ->
                                ( { model | buildState = BuildFailed err }, Cmd.none )

        PollBuild _ ->
            case ( model.selected, model.buildState ) of
                ( Just device, Building { requestHash } ) ->
                    if String.isEmpty requestHash then
                        ( model, Cmd.none )

                    else
                        ( model, pollBuild device (Set.toList model.features) requestHash )

                _ ->
                    ( model, Cmd.none )

        CopySha256 hash ->
            ( { model | copied = True }, copyText hash )

        ResetCopied _ ->
            ( { model | copied = False }, Cmd.none )

        OnUrlRequest urlRequest ->
            case urlRequest of
                Browser.Internal url ->
                    if isExternalPath url.path then
                        ( model, Nav.load (Url.toString url) )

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
            in
            if not filterChanged && not deviceChanged then
                ( model, Cmd.none )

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
                                ( CatalogLoaded catalog, Just dev ) ->
                                    visibleCountCovering dev catalog.devices parsed.query parsed.archFilter baseVisible

                                _ ->
                                    baseVisible
                    in
                    ( { model
                        | query = parsed.query
                        , archFilter = parsed.archFilter
                        , visibleCount = nextVisible
                      }
                    , Cmd.none
                    )

                else
                    case parsed.deviceKey of
                        Nothing ->
                            ( { model
                                | query = parsed.query
                                , archFilter = parsed.archFilter
                                , visibleCount = baseVisible
                              }
                                |> clearSelectionState
                            , Cmd.none
                            )

                        Just newKey ->
                            case model.catalog of
                                CatalogLoaded catalog ->
                                    case findDeviceByKey newKey catalog.devices of
                                        Just dev ->
                                            let
                                                nextVisible =
                                                    visibleCountCovering dev catalog.devices parsed.query parsed.archFilter baseVisible
                                            in
                                            ( { model
                                                | query = parsed.query
                                                , archFilter = parsed.archFilter
                                                , visibleCount = nextVisible
                                              }
                                                |> selectDeviceState dev
                                            , scrollToSelectedCmd 3
                                            )

                                        Nothing ->
                                            ( { model
                                                | query = parsed.query
                                                , archFilter = parsed.archFilter
                                                , visibleCount = baseVisible
                                              }
                                                |> clearSelectionState
                                            , Cmd.none
                                            )

                                _ ->
                                    ( { model
                                        | query = parsed.query
                                        , archFilter = parsed.archFilter
                                        , visibleCount = baseVisible
                                      }
                                        |> clearSelectionState
                                        |> (\m -> { m | pendingDevice = Just newKey })
                                    , Cmd.none
                                    )

        ScrolledToSelected retriesLeft result ->
            case result of
                Ok () ->
                    ( model, Cmd.none )

                Err _ ->
                    if retriesLeft > 0 && model.selected /= Nothing then
                        ( model
                        , Process.sleep 20
                            |> Task.andThen (\_ -> scrollToSelectedTask)
                            |> Task.attempt (ScrolledToSelected (retriesLeft - 1))
                        )

                    else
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

        copiedSub =
            if model.copied then
                Time.every copiedResetMs ResetCopied

            else
                Sub.none
    in
    Sub.batch [ pollSub, copiedSub ]



-- HTTP & DECODERS


fetchCatalog : Cmd Msg
fetchCatalog =
    Http.get
        { url = "/api/devices"
        , expect = expectJsonWithError GotCatalog catalogDecoder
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


pollBuild : Device -> List String -> String -> Cmd Msg
pollBuild device features hash =
    let
        featuresQuery =
            if List.isEmpty features then
                ""

            else
                "&features=" ++ encodeQueryParam (String.join "," features)

        url =
            "/api/build/"
                ++ hash
                ++ "?target="
                ++ encodeQueryParam device.target
                ++ "&profile="
                ++ encodeQueryParam device.id
                ++ featuresQuery
    in
    Http.get
        { url = url
        , expect = expectJsonWithError (GotBuildResponse (deviceKey device) features) buildResponseDecoder
        }


encodeQueryParam : String -> String
encodeQueryParam s =
    s
        |> String.replace "%" "%25"
        |> String.replace "/" "%2F"
        |> String.replace "&" "%26"
        |> String.replace "=" "%3D"
        |> String.replace "?" "%3F"
        |> String.replace "#" "%23"
        |> String.replace " " "%20"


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


catalogDecoder : Decoder Catalog
catalogDecoder =
    Decode.map4 Catalog
        (Decode.field "release" Decode.string)
        (Decode.field "count" Decode.int)
        (Decode.field "feed_arches" (Decode.list Decode.string))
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


buildResponseDecoder : Decoder BuildResponse
buildResponseDecoder =
    Decode.field "status" Decode.string
        |> Decode.andThen
            (\status ->
                case status of
                    "ready" ->
                        Decode.map BuildReady buildResultDecoder

                    "building" ->
                        Decode.map2 (\hash detail -> BuildBuilding { requestHash = hash, detail = detail })
                            (Decode.field "request_hash" Decode.string)
                            (Decode.oneOf
                                [ Decode.field "detail" Decode.string
                                , Decode.succeed "Building on OpenWrt ASU…"
                                ]
                            )

                    other ->
                        Decode.fail ("Unknown build status: " ++ other)
            )


buildResultDecoder : Decoder BuildResult
buildResultDecoder =
    Decode.map7 BuildResult
        (Decode.oneOf [ Decode.field "cached" Decode.bool, Decode.succeed False ])
        (Decode.field "download_url" Decode.string)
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


viewHeader : CatalogState -> Html Msg
viewHeader catalogState =
    let
        metaText =
            case catalogState of
                LoadingCatalog ->
                    "OpenWrt 25.12.6 · loading…"

                CatalogLoaded catalog ->
                    "OpenWrt " ++ catalog.release ++ " · " ++ String.fromInt catalog.count ++ " devices"

                CatalogFailed _ ->
                    "OpenWrt 25.12.6"
    in
    header [ class "header" ]
        [ h1 [ class "wordmark" ] [ text "Headwires" ]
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


viewSelectedBar : Model -> Html Msg
viewSelectedBar model =
    case model.selected of
        Nothing ->
            text ""

        Just device ->
            let
                release =
                    case model.catalog of
                        CatalogLoaded c ->
                            c.release

                        _ ->
                            "25.12.6"

                stockUrl =
                    case model.buildState of
                        Ready res ->
                            res.stockOpenwrtUrl

                        _ ->
                            stockUrlFor release device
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
                , viewFeatureToggles model.features
                , viewBuildArea model.buildState model.copied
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


viewBuildArea : BuildState -> Bool -> Html Msg
viewBuildArea buildState copied =
    case buildState of
        Idle ->
            div [ class "build-actions" ]
                [ button
                    [ type_ "button"
                    , class "action-btn"
                    , onClick StartBuild
                    ]
                    [ text "Build sysupgrade image →" ]
                ]

        Requesting ->
            div [ class "build-actions" ]
                [ span [ class "status-text" ] [ text "Requesting build…" ] ]

        Building { detail } ->
            let
                label =
                    if String.isEmpty detail then
                        "Building on OpenWrt ASU…"

                    else
                        detail
            in
            div [ class "build-actions" ]
                [ span [ class "status-text" ] [ text label ] ]

        BuildFailed err ->
            div [ class "build-error-wrap" ]
                [ p [ class "error-text", attribute "role" "alert" ] [ text err ]
                , div [ class "build-actions" ]
                    [ button
                        [ type_ "button"
                        , class "action-btn"
                        , onClick StartBuild
                        ]
                        [ text "Build sysupgrade image →" ]
                    ]
                ]

        Ready res ->
            div [ class "build-ready" ]
                [ div [ class "download-row" ]
                    [ a
                        [ class "download-link"
                        , href res.downloadUrl
                        , download res.filename
                        ]
                        [ text ("Download " ++ res.filename) ]
                    , span [ class "download-size mono" ]
                        [ text
                            (formatBytes res.size
                                ++ (if res.cached then
                                        " · cached"

                                    else
                                        ""
                                   )
                            )
                        ]
                    ]
                , div [ class "sha-row" ]
                    [ span [ class "sha-label mono" ] [ text "SHA-256" ]
                    , code [ class "sha-value mono" ] [ text res.sha256 ]
                    , button
                        [ type_ "button"
                        , class "copy-link"
                        , onClick (CopySha256 res.sha256)
                        ]
                        [ text
                            (if copied then
                                "Copied"

                             else
                                "Copy"
                            )
                        ]
                    ]
                ]


viewCatalog : Model -> Html Msg
viewCatalog model =
    case model.catalog of
        LoadingCatalog ->
            p [ class "list-status" ] [ text "Loading supported devices…" ]

        CatalogFailed err ->
            p [ class "error-text", attribute "role" "alert" ] [ text err ]

        CatalogLoaded catalog ->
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
                p [ class "list-status" ] [ text "No routers match your filter." ]

            else
                section [ class "device-section", attribute "aria-label" "Supported routers" ]
                    [ div [ class "device-list", attribute "role" "listbox" ]
                        (List.map (viewDeviceRow model.selected) visible)
                    , if remaining > 0 then
                        div [ class "show-more-row" ]
                            [ button
                                [ type_ "button"
                                , class "text-link"
                                , onClick ShowMore
                                ]
                                [ text ("Show more (" ++ String.fromInt remaining ++ " remaining)") ]
                            ]

                      else
                        text ""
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
            case model.buildState of
                Ready res ->
                    res.filename

                _ ->
                    "headwires-...-sysupgrade.bin"
    in
    section [ class "instructions", attribute "aria-labelledby" "flashing-heading" ]
        [ h2 [ class "section-heading", Html.Attributes.id "flashing-heading" ] [ text "Flashing" ]
        , div [ class "instructions-group" ]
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
        , p [ class "revert-note" ]
            [ text "To revert to stock OpenWrt, download the upstream image from the device's "
            , strong [] [ text "Stock OpenWrt ↗" ]
            , text " link."
            ]
        ]
